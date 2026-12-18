//! The option-chain widget: the made-up chain on one of its expiries,
//! repriced on every tick, as a table, an IV smile or a Greeks heatmap.
//!
//! The figures come from [`crate::chain_view`]: the core's Black-76 on the
//! synthetic future from put-call parity. A click on a call's or a put's
//! price adds a leg to the basket the options tools share, bought or sold
//! as the widget's toggle says; nothing here places an order. In Demo there
//! is one underlying, so the chain reads the same on every link colour; its
//! colour is kept for when there are more.

use std::rc::Rc;

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_ui::{
    chart::decimal,
    plot::{Body, Line, Mark, Plot},
    widgets::numbers_family,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary, option_kind},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Value, json};

use super::WidgetHandles;
use crate::analytics::Iv;
use crate::chain_view::{
    self, ChainLook, ChainRow, ChainSettings, ChainView, Greek, HEAT_COLUMNS, MAX_EACH_SIDE,
    MIN_EACH_SIDE, SideCell,
};
use crate::payoff_view::slot_of;

/// The name the layout knows this panel by.
pub const NAME: &str = "Chain";

/// A number column's width.
const COL_W: f32 = 66.;
/// The strike column's width.
const STRIKE_W: f32 = 76.;

/// The panel's title: `Option chain · Expiry 15 Dec 2026, 15:30 IST`.
#[must_use]
pub fn title(expiry: IstDateTime) -> String {
    format!(
        "{} · {} {}",
        glossary::OPTION_CHAIN,
        glossary::EXPIRY,
        en_in::date_time(expiry)
    )
}

/// The table's number columns on one side, from the strike outwards, with
/// the Greeks when they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Ltp,
    Change,
    Iv,
    Greek(Greek),
    TimeValue,
    Intrinsic,
    Oi,
    OiChange,
}

fn columns(greeks: bool) -> Vec<Column> {
    let mut out = vec![Column::Ltp, Column::Change, Column::Iv];
    if greeks {
        out.extend(Greek::ALL.map(Column::Greek));
    }
    out.extend([
        Column::TimeValue,
        Column::Intrinsic,
        Column::Oi,
        Column::OiChange,
    ]);
    out
}

const fn heading(column: Column) -> &'static str {
    match column {
        Column::Ltp => glossary::LTP,
        Column::Change => desk::CHANGE_PCT,
        Column::Iv => glossary::IV,
        Column::Greek(g) => g.name(),
        Column::TimeValue => desk::TIME_VALUE,
        Column::Intrinsic => desk::INTRINSIC,
        Column::Oi => glossary::OI,
        Column::OiChange => desk::OI_CHANGE,
    }
}

/// The option-chain panel.
pub struct ChainPanel {
    h: WidgetHandles,
    link: LinkColour,
    settings: ChainSettings,
    expiries: Vec<IstDateTime>,
    view: ChainView,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ChainPanel {
    /// A chain widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let settings = ChainSettings::saved(saved);
        let feed = &h.market.read(cx).feed;
        let expiries = feed.expiries();
        let expiry = expiries[settings.expiry.min(expiries.len() - 1)];
        let view = chain_view::build(feed, expiry, settings.each_side);
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            settings,
            expiries,
            view,
            focus: cx.focus_handle(),
            _subs: vec![
                on_tick,
                on_look,
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let feed = &self.h.market.read(cx).feed;
        // The expiries roll when one passes.
        self.expiries = feed.expiries();
        let i = self.settings.expiry.min(self.expiries.len() - 1);
        self.view = chain_view::build(feed, self.expiries[i], self.settings.each_side);
        cx.notify();
    }

    fn change(&mut self, settings: ChainSettings, cx: &mut Context<'_, Self>) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        self.rebuild(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
    }

    /// Adds the `kind` option at `strike` to the basket.
    fn add_leg(
        &mut self,
        kind: OptionKind,
        strike: f64,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let leg = chain_view::leg_for(
            self.settings.click_side(),
            kind,
            strike,
            self.view.expiry,
            1,
        );
        let added = self.h.basket.update(cx, |b, cx| {
            let mut added = None;
            b.change(cx, |basket| added = basket.add(leg));
            added
        });
        let notice = if added.is_some() {
            Notification::info(desk::LEG_ADDED)
        } else {
            Notification::warning(desk::BASKET_FULL)
        };
        window.push_notification(notice, cx);
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn controls(&self, cx: &mut Context<'_, Self>) -> Div {
        let s = self.settings;
        let modes = h_flex()
            .gap_1()
            .children(ChainLook::ALL.iter().map(|&mode| {
                let chosen = mode == s.mode;
                Button::new(("chain-mode", mode as usize))
                    .xsmall()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .selected(chosen)
                    .label(mode.name())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.change(ChainSettings { mode, ..s }, cx);
                    }))
            }));
        let expiries = h_flex()
            .gap_1()
            .children(self.expiries.iter().enumerate().map(|(i, e)| {
                let chosen = i == s.expiry;
                Button::new(("chain-expiry", i))
                    .xsmall()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .selected(chosen)
                    .label(chain_view::expiry_text(*e))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.change(ChainSettings { expiry: i, ..s }, cx);
                    }))
            }));
        let fewer = s.each_side.saturating_sub(1).max(MIN_EACH_SIDE);
        let more = (s.each_side + 1).min(MAX_EACH_SIDE);
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .px_2()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(modes)
            .child(expiries)
            .child(
                Button::new("chain-greeks")
                    .xsmall()
                    .outline()
                    .selected(s.greeks)
                    .label(desk::GREEKS)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let greeks = !s.greeks;
                        this.change(ChainSettings { greeks, ..s }, cx);
                    })),
            )
            .child(
                Button::new("chain-oi-unit")
                    .xsmall()
                    .outline()
                    .label(s.oi_unit.name())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let oi_unit = s.oi_unit.other();
                        this.change(ChainSettings { oi_unit, ..s }, cx);
                    })),
            )
            .child(
                Button::new("chain-click")
                    .xsmall()
                    .outline()
                    .label(if s.click_sells {
                        desk::CLICK_ADDS_SELL
                    } else {
                        desk::CLICK_ADDS_BUY
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let click_sells = !s.click_sells;
                        this.change(ChainSettings { click_sells, ..s }, cx);
                    })),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("chain-fewer")
                            .xsmall()
                            .ghost()
                            .label("−")
                            .tooltip(desk::FEWER_STRIKES)
                            .disabled(s.each_side <= MIN_EACH_SIDE)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.change(
                                    ChainSettings {
                                        each_side: fewer,
                                        ..s
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(numbers_family(cx))
                            .child(format!(
                                "{} {}",
                                en_in::number(Decimal::from(s.each_side), 0),
                                desk::STRIKES_EACH_SIDE
                            )),
                    )
                    .child(
                        Button::new("chain-more")
                            .xsmall()
                            .ghost()
                            .label("+")
                            .tooltip(desk::MORE_STRIKES)
                            .disabled(s.each_side >= MAX_EACH_SIDE)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.change(
                                    ChainSettings {
                                        each_side: more,
                                        ..s
                                    },
                                    cx,
                                );
                            })),
                    ),
            )
    }

    fn cell_text(&self, side: &SideCell, column: Column) -> String {
        let unit = self.settings.oi_unit;
        match column {
            Column::Ltp => side.ltp_text(),
            Column::Change => side.change_text(),
            Column::Iv => side.iv_text(),
            Column::Greek(g) => side.greek_text(g),
            Column::TimeValue => side.time_value_text(),
            Column::Intrinsic => side.intrinsic_text(),
            Column::Oi => side.oi_text(unit),
            Column::OiChange => side.oi_change_text(unit),
        }
    }

    fn side_cells(
        &self,
        i: usize,
        row: &ChainRow,
        kind: OptionKind,
        numbers: &SharedString,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let side = *row.side(kind);
        let strike = row.strike;
        let mut cols = columns(self.settings.greeks);
        if kind == OptionKind::Call {
            cols.reverse();
        }
        cols.into_iter()
            .map(|column| {
                let text = self.cell_text(&side, column);
                let base = div()
                    .w(px(COL_W))
                    .flex_none()
                    .px_1()
                    .text_right()
                    .font_family(numbers.clone())
                    .when(side.itm, |d| d.bg(theme.muted.opacity(0.5)));
                if column == Column::Ltp {
                    let id = (i * 2 + usize::from(kind == OptionKind::Put)) as u64;
                    return base
                        .child(
                            div()
                                .id(ElementId::NamedInteger("chain-price".into(), id))
                                .cursor_pointer()
                                .rounded_sm()
                                .hover(|d| d.bg(theme.primary.opacity(0.2)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(text)
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.add_leg(kind, strike, window, cx);
                                })),
                        )
                        .into_any_element();
                }
                let ink = match column {
                    Column::Change => side.change_pct.map(|c| {
                        if c.is_sign_negative() {
                            colours.down
                        } else {
                            colours.up
                        }
                    }),
                    _ => None,
                };
                base.when_some(ink, |d, ink| d.text_color(ink))
                    .child(text)
                    .into_any_element()
            })
            .collect()
    }

    fn table(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let numbers = numbers_family(cx);
        let cols = columns(self.settings.greeks);
        let mut calls = cols.clone();
        calls.reverse();
        let head = |c: Column| {
            div()
                .w(px(COL_W))
                .flex_none()
                .px_1()
                .text_right()
                .child(heading(c))
        };
        let header = h_flex()
            .py_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .children(calls.iter().map(|&c| head(c)))
            .child(
                div()
                    .w(px(STRIKE_W))
                    .flex_none()
                    .text_center()
                    .child(glossary::STRIKE),
            )
            .children(cols.iter().map(|&c| head(c)));
        let sides = h_flex()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                div()
                    .flex_1()
                    .text_center()
                    .text_color(colours.down)
                    .child(format!(
                        "{} ({})",
                        desk::CALLS,
                        option_kind(OptionKind::Call)
                    )),
            )
            .child(div().w(px(STRIKE_W)).flex_none())
            .child(
                div()
                    .flex_1()
                    .text_center()
                    .text_color(colours.up)
                    .child(format!("{} ({})", desk::PUTS, option_kind(OptionKind::Put))),
            );
        #[allow(clippy::cast_precision_loss)]
        let width = (2 * cols.len()) as f32 * COL_W + STRIKE_W;
        let mut table = v_flex().w(px(width)).child(sides).child(header);
        let rows = self.view.rows.clone();
        for (i, row) in rows.iter().enumerate() {
            let calls = self.side_cells(i, row, OptionKind::Call, &numbers, cx);
            let puts = self.side_cells(i, row, OptionKind::Put, &numbers, cx);
            table = table.child(
                h_flex()
                    .py_0p5()
                    .text_sm()
                    .border_b_1()
                    .border_color(theme.border.opacity(0.4))
                    .when(row.atm, |d| d.bg(theme.primary.opacity(0.12)))
                    .children(calls)
                    .child(
                        div()
                            .w(px(STRIKE_W))
                            .flex_none()
                            .text_center()
                            .font_family(numbers.clone())
                            .font_weight(if row.atm {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .when(row.atm, |d| d.text_color(theme.primary))
                            .child(row.strike_text()),
                    )
                    .children(puts),
            );
        }
        div()
            .id("chain-table")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .child(table)
            .into_any_element()
    }

    fn smile(&self, cx: &App) -> AnyElement {
        let look = *self.h.appearance.read(cx);
        let colours = look.chart_colours();
        let (strikes, calls, puts) = chain_view::smile(&self.view);
        let slots = strikes.len().max(2);
        let mut marks = Vec::new();
        if let Some(at) = self.view.forward.and_then(|f| slot_of(&strikes, f)) {
            marks.push(Mark {
                at,
                colour: colours.ink,
                label: format!("{} {}", desk::SYNTHETIC_FUTURE, self.view.forward_text()),
                right: false,
            });
        }
        let every = (strikes.len() / 6).max(1);
        #[allow(clippy::cast_precision_loss)]
        let labels = strikes
            .iter()
            .enumerate()
            .filter(|(i, _)| i % every == 0)
            .map(|(i, s)| (i as f64, en_in::number(decimal(*s), 0)))
            .collect();
        v_flex()
            .flex_1()
            .min_h_0()
            .p_2()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .text_xs()
                    .child(div().text_color(colours.down).child(desk::CALL_IV))
                    .child(div().text_color(colours.up).child(desk::PUT_IV)),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Plot::new(
                        "chain-smile",
                        Body::Lines(vec![
                            Line::new(calls, colours.down).dots(),
                            Line::new(puts, colours.up).dots(),
                        ]),
                        slots,
                        Rc::new(|v| en_in::percent(decimal(v), 1)),
                        colours,
                    )
                    .x_labels(labels)
                    .upright(marks)
                    .min_span(1.0)
                    .text_scale(look.text_scale()),
                ),
            )
            .into_any_element()
    }

    fn heatmap(&self, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let heat = chain_view::heatmap(&self.view);
        let header = h_flex()
            .py_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(STRIKE_W)).flex_none().child(glossary::STRIKE))
            .children(HEAT_COLUMNS.iter().map(|(kind, greek)| {
                div()
                    .w(px(COL_W))
                    .flex_none()
                    .px_1()
                    .text_right()
                    .child(format!("{} {}", option_kind(*kind), greek.name()))
            }));
        let mut grid = v_flex().child(header);
        for (row, cells) in self.view.rows.iter().zip(&heat) {
            grid = grid.child(
                h_flex()
                    .text_sm()
                    .font_family(numbers.clone())
                    .child(
                        div()
                            .w(px(STRIKE_W))
                            .flex_none()
                            .when(row.atm, |d| {
                                d.text_color(theme.primary).font_weight(FontWeight::BOLD)
                            })
                            .child(row.strike_text()),
                    )
                    .children(cells.iter().zip(HEAT_COLUMNS).map(|(h, (_, greek))| {
                        div()
                            .w(px(COL_W))
                            .flex_none()
                            .px_1()
                            .py_0p5()
                            .text_right()
                            .when(h.value.is_some(), |d| {
                                #[allow(clippy::cast_possible_truncation)]
                                let alpha = (0.08 + 0.62 * h.shade) as f32;
                                d.bg(theme.primary.opacity(alpha))
                            })
                            .child(
                                h.value
                                    .map_or_else(|| desk::NO_VALUE.to_owned(), |v| greek.text(v)),
                            )
                    })),
            );
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("chain-heatmap")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .p_2()
                    .child(grid),
            )
            .child(super::foot_note(desk::HEATMAP_SHADING, cx))
            .into_any_element()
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
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), self.link));
        state
    }
}
impl Panel for ChainPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(title(self.view.expiry), self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(glossary::OPTION_CHAIN.into())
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
impl ChainPanel {
    fn render_demo(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let atm_iv = self.view.atm_iv().map_or_else(
            || desk::NO_IV.to_owned(),
            |v| chain_view::iv_text(Iv::Value(v)),
        );
        let figures = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_4()
            .gap_y_1()
            .px_2()
            .py_1()
            .child(super::figure(
                desk::SYNTHETIC_FUTURE,
                self.view.forward_text(),
                None,
                cx,
            ))
            .child(super::figure(desk::ATM_IV, atm_iv, None, cx));
        let body = match self.settings.mode {
            ChainLook::Table => self.table(cx),
            ChainLook::Smile => self.smile(cx),
            ChainLook::Heatmap => self.heatmap(cx),
        };
        v_flex()
            .size_full()
            .child(self.controls(cx))
            .child(figures)
            .child(body)
            .when(!self.view.tradable, |d| {
                d.child(super::foot_note(desk::LATER_EXPIRY_NOTE, cx))
            })
            .child(super::foot_note(desk::CHAIN_DETAIL, cx))
    }
}

impl Render for ChainPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let practice = self.h.practice.read(cx).in_practice();
        if practice {
            return v_flex()
                .size_full()
                .child(crate::practice_view::banner(
                    flinttrade_view::words::practice::DEMO_ONLY,
                    cx,
                ))
                .child(div().flex_1().min_h_0().child(self.render_demo(cx)))
                .into_any_element();
        }
        self.render_demo(cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    #[::core::prelude::v1::test]
    fn the_title_names_the_expiry() {
        let expiry = IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 15).expect("date"),
            Time::from_hms(15, 30, 0).expect("time"),
        );
        assert_eq!(
            title(expiry),
            "Option chain · Expiry 15 Dec 2026, 15:30 IST"
        );
    }

    #[::core::prelude::v1::test]
    fn the_table_mirrors_its_columns_and_shows_greeks_on_request() {
        let plain = columns(false);
        assert_eq!(plain.first(), Some(&Column::Ltp));
        assert!(!plain.iter().any(|c| matches!(c, Column::Greek(_))));
        let greeks = columns(true);
        assert_eq!(greeks.len(), plain.len() + 4);
        let headings: Vec<&str> = greeks.iter().map(|c| heading(*c)).collect();
        assert!(headings.contains(&"Gamma") && headings.contains(&"Intrinsic"));
    }
}
