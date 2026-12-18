//! The positions widget: the Demo book's open and closed positions with
//! their day and total P&L, the totals, a small plot of the day P&L through
//! the session, and Exit and Exit all buttons.
//!
//! The figures come from the in-memory Demo account that the Demo order
//! gate fills ([`crate::positions_view`]). Exit and Exit all are Demo
//! orders like any other: they go through [`order_gate::submit`] and the
//! gate, and nothing else here places or changes an order. Clicking a row
//! shows its instrument on the widget's link colour.

use std::rc::Rc;

use flinttrade_core::Decimal;
use flinttrade_ui::{
    chart::decimal,
    plot::{Body, Line, Mark, Plot},
    widgets::numbers_family,
};
use flinttrade_view::{
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    instrument::Instrument,
    order_gate,
    positions_view::{self, PositionsView, Row},
    scan_view::closed_mark,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Positions";

/// How tall the day P&L plot is.
const TRACK_HEIGHT: f32 = 120.;

/// The table's narrowest width; a narrower widget scrolls it sideways.
const TABLE_MIN_W: f32 = 720.;

/// The positions panel.
pub struct PositionsPanel {
    h: WidgetHandles,
    link: LinkColour,
    view: PositionsView,
    /// The day P&L per candle of the session.
    track: Vec<f64>,
    /// When the track was last worked out: the newest closed candle and the
    /// journal's length.
    track_key: (u64, usize),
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
        let on_tick = cx.observe(&h.market, |this, _, cx| this.refresh(cx));
        let on_account = cx.observe(&h.account, |this, _, cx| this.refresh(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            view: PositionsView::default(),
            track: Vec::new(),
            track_key: (u64::MAX, usize::MAX),
            focus: cx.focus_handle(),
            _subs: vec![
                on_tick,
                on_account,
                on_look,
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        };
        panel.refresh(cx);
        panel
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let feed = &self.h.market.read(cx).feed;
        let account = self.h.account.read(cx);
        self.view = positions_view::build(feed, account.books(), account.journal());
        let key = (closed_mark(feed), account.journal().len());
        if key == self.track_key {
            if let Some(last) = self.track.last_mut() {
                *last = f64::try_from(self.view.day).unwrap_or(0.0);
            }
        } else {
            self.track = positions_view::session_track(feed, account.journal(), self.view.day);
            self.track_key = key;
        }
        cx.notify();
    }

    /// Exits `instrument` through the Demo order gate.
    fn exit(&mut self, instrument: Instrument, window: &mut Window, cx: &mut Context<'_, Self>) {
        order_gate::submit(positions_view::exit(instrument), window, cx);
        self.refresh(cx);
    }

    /// Exits every open position through the Demo order gate.
    fn exit_all(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        order_gate::submit(positions_view::exit_all(), window, cx);
        self.refresh(cx);
    }

    /// Shows `instrument` on this widget's colour.
    fn follow(&self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        let link = self.link;
        self.h.links.update(cx, |l, cx| l.set(link, instrument, cx));
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn pnl_ink(&self, value: Decimal, cx: &App) -> Hsla {
        let colours = self.h.appearance.read(cx).chart_colours();
        if value.round_dp(2).is_zero() {
            cx.theme().foreground
        } else if value.is_sign_negative() {
            colours.down
        } else {
            colours.up
        }
    }

    fn plot(&self, cx: &App) -> AnyElement {
        let look = *self.h.appearance.read(cx);
        let colours = look.chart_colours();
        let ink = self.pnl_ink(self.view.day, cx);
        let slots = self.track.len().max(2);
        let mut values: Vec<Option<f64>> = self.track.iter().copied().map(Some).collect();
        if values.len() == 1 {
            values.insert(0, Some(0.0));
        }
        Plot::new(
            "positions-track",
            Body::Lines(vec![Line::new(values, ink)]),
            slots,
            Rc::new(|v| positions_view::pnl_axis(decimal(v))),
            colours,
        )
        .levels(vec![Mark {
            at: 0.0,
            colour: colours.dim,
            label: String::new(),
            right: false,
        }])
        .text_scale(look.text_scale())
        .into_any_element()
    }

    fn row(&self, i: usize, r: &Row, numbers: &SharedString, cx: &mut Context<'_, Self>) -> Div {
        let theme = cx.theme().clone();
        let instrument = r.instrument;
        let day_ink = self.pnl_ink(r.day, cx);
        let total_ink = self.pnl_ink(r.total, cx);
        h_flex()
            .px_2()
            .py_0p5()
            .gap_2()
            .text_sm()
            .items_center()
            .when(!r.open, |d| d.text_color(theme.muted_foreground))
            .child(
                div()
                    .id(("position", i))
                    .flex_1()
                    .min_w(px(120.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .child(r.symbol.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.follow(instrument, cx);
                    })),
            )
            .child(cell(r.side, 48.))
            .child(num(r.lots.clone(), 40., numbers))
            .child(num(r.quantity.clone(), 56., numbers))
            .child(num(r.avg.clone(), 72., numbers))
            .child(num(r.ltp.clone(), 72., numbers))
            .child(num(r.day_text.clone(), 80., numbers).text_color(day_ink))
            .child(num(r.total_text.clone(), 80., numbers).text_color(total_ink))
            .child(div().w(px(52.)).flex_none().when(r.open, |d| {
                d.child(
                    Button::new(("exit", i))
                        .xsmall()
                        .outline()
                        .label(desk::EXIT)
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.exit(instrument, window, cx);
                        })),
                )
            }))
    }
}

/// A text cell `width` pixels wide.
fn cell(text: impl Into<SharedString>, width: f32) -> Div {
    div().w(px(width)).flex_none().child(text.into())
}

/// A number cell `width` pixels wide, right-aligned in the numbers face.
fn num(text: String, width: f32, numbers: &SharedString) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .text_right()
        .font_family(numbers.clone())
        .child(text)
}

impl EventEmitter<PanelEvent> for PositionsPanel {}
impl Focusable for PositionsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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

impl PositionsPanel {
    fn render_demo(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let v = self.view.clone();
        let figure = |label: &'static str, value: Decimal, big: bool, cx: &App| {
            v_flex()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(
                    div()
                        .when(big, |d| d.text_lg())
                        .when(!big, |d| d.text_sm())
                        .font_family(numbers.clone())
                        .text_color(self.pnl_ink(value, cx))
                        .child(positions_view::pnl_text(value)),
                )
        };
        let summary = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_4()
            .flex_wrap()
            .items_end()
            .border_b_1()
            .border_color(theme.border)
            .child(figure(desk::TOTAL_PNL, v.total, true, cx))
            .child(figure(desk::DAY_PNL, v.day, false, cx))
            .child(figure(desk::UNREALISED_PNL, v.unrealised, false, cx))
            .child(figure(desk::REALISED_PNL, v.realised, false, cx))
            .child(div().flex_1())
            .child(
                Button::new("exit-all")
                    .small()
                    .danger()
                    .label(desk::EXIT_ALL)
                    .disabled(!v.can_exit_all())
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.exit_all(window, cx);
                    })),
            );
        if !v.any() {
            return v_flex()
                .size_full()
                .child(summary)
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .p_4()
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(desk::NO_POSITIONS),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(desk::NO_POSITIONS_DETAIL),
                        ),
                )
                .into_any_element();
        }
        let header = h_flex()
            .px_2()
            .py_1()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w(px(120.)).child(desk::INSTRUMENT))
            .child(cell(desk::SIDE, 48.))
            .child(cell(glossary::LOTS, 40.).text_right())
            .child(cell(glossary::QUANTITY, 56.).text_right())
            .child(cell(glossary::AVERAGE_PRICE, 72.).text_right())
            .child(cell(glossary::LTP, 72.).text_right())
            .child(cell(desk::DAY_PNL, 80.).text_right())
            .child(cell(glossary::PNL, 80.).text_right())
            .child(div().w(px(52.)).flex_none());
        let heading = |text: &'static str, count: usize| {
            div()
                .px_2()
                .pt_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(format!("{text} ({count})"))
        };
        let mut table = v_flex().min_w(px(TABLE_MIN_W)).child(header);
        if !v.open.is_empty() {
            table = table.child(heading(desk::OPEN_POSITIONS, v.open.len()));
            for (i, r) in v.open.iter().enumerate() {
                table = table.child(self.row(i, r, &numbers, cx));
            }
        }
        if !v.closed.is_empty() {
            table = table.child(heading(desk::CLOSED_POSITIONS, v.closed.len()));
            for (i, r) in v.closed.iter().enumerate() {
                table = table.child(self.row(v.open.len() + i, r, &numbers, cx));
            }
        }
        let day_ink = self.pnl_ink(v.day, cx);
        let total_ink = self.pnl_ink(v.total, cx);
        let totals = h_flex()
            .px_2()
            .py_1()
            .gap_2()
            .text_sm()
            .border_t_1()
            .border_color(theme.border)
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_1().min_w(px(120.)).child(desk::TOTAL))
            .child(div().w(px(48. + 40. + 56. + 72. + 72. + 32.)).flex_none())
            .child(num(positions_view::pnl_text(v.day), 80., &numbers).text_color(day_ink))
            .child(num(positions_view::pnl_text(v.total), 80., &numbers).text_color(total_ink))
            .child(div().w(px(52.)).flex_none());
        v_flex()
            .size_full()
            .child(summary)
            .child(
                v_flex()
                    .flex_none()
                    .px_2()
                    .pt_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(desk::PNL_THROUGH_SESSION),
                    )
                    .child(div().h(px(TRACK_HEIGHT)).w_full().child(self.plot(cx))),
            )
            .child(
                div()
                    .id("positions-table")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .child(table.child(totals)),
            )
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::POSITIONS_DETAIL),
            )
            .into_any_element()
    }
}

impl Render for PositionsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let practice = self.h.practice.clone();
        if practice.read(cx).in_practice() {
            return crate::practice_view::positions(practice.read(cx), cx);
        }
        self.render_demo(cx).into_any_element()
    }
}
