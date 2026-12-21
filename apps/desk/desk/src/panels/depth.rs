//! The depth widget: the five-level book of the instrument on its
//! link colour, bids beside asks with their quantities and orders, the
//! total quantity each side, the spread and the day's open, high, low and
//! previous close.
//!
//! Like the chart, a depth widget on a link colour shows what that colour
//! follows, and one that is not linked keeps its own pick. Nothing here
//! places an order.
//!
//! In Practice with Upstox connected it reads the live prices: the five
//! levels Upstox sends in full mode ([`depth_view::build_live`]). It tells
//! the live prices what it shows ([`LinkBus::depth_shows`]), so the stream
//! carries that instrument's five levels and no other's. With no prices it
//! shows its empty state; once the market closes it keeps the last book.
//! In the tests the book is the test market's ([`crate::depth`]).

use flinttrade_core::codes::OptionKind;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{
    theme::LinkColour,
    words::{self, desk, glossary},
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::SaveRequest;
use crate::{
    depth_view::{self, DepthView},
    feed::OptionCandles,
    instrument::{Instrument, LinkBus},
    look::Appearance,
    market::Market,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Depth";

/// The depth panel.
pub struct DepthPanel {
    market: Entity<Market>,
    links: Entity<LinkBus>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    link: LinkColour,
    /// The widget's own pick, kept for when it is not linked.
    own: Instrument,
    cache: OptionCandles,
    /// What the widget shows; none while the market has no prices.
    view: Option<DepthView>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl DepthPanel {
    /// A depth widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        links: Entity<LinkBus>,
        save: Entity<SaveRequest>,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let link = super::saved_link(saved, default_link);
        let own = super::chart::saved_instrument(saved);
        let on_tick = cx.observe(&market, |this, _, cx| this.refresh(cx));
        let on_links = cx.observe(&links, |this, _, cx| this.refresh(cx));
        let on_look = cx.observe(&appearance, |_, _, cx| cx.notify());
        // The live prices stop streaming this widget's five levels once it
        // closes.
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.depth_shows(id, None, cx));
        })
        .detach();
        let mut this = Self {
            market,
            links,
            appearance,
            save,
            link,
            own,
            cache: OptionCandles::default(),
            view: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_links, on_look],
        };
        this.refresh(cx);
        this
    }

    /// What the widget shows now.
    fn shown(&self, cx: &App) -> Instrument {
        self.links.read(cx).links.follow(self.link, self.own)
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        let id = cx.entity_id().as_u64();
        self.links
            .update(cx, |l, cx| l.depth_shows(id, Some(shown), cx));
        let market = self.market.read(cx);
        let view = match market.feed.as_ref() {
            Some(feed) => {
                let series = feed.series_for(shown, &mut self.cache);
                Some(depth_view::build(feed, shown, &series))
            }
            None => depth_view::build_live(&market.live, shown, crate::top_bar::now()),
        };
        if view != self.view {
            self.view = view;
            cx.notify();
        }
    }

    /// Shows `instrument`, on this widget's colour.
    fn pick(&mut self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        self.own = instrument;
        let link = self.link;
        self.links.update(cx, |l, cx| l.set(link, instrument, cx));
        self.refresh(cx);
        self.save.update(cx, |_, cx| cx.notify());
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link == self.link {
            return;
        }
        // Leaving a colour keeps what it showed as the widget's own.
        self.own = self.shown(cx);
        self.link = link;
        self.refresh(cx);
        self.save.update(cx, |_, cx| cx.notify());
    }
}

impl EventEmitter<PanelEvent> for DepthPanel {}
impl Focusable for DepthPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for DepthPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let mut saved = super::with_link(Value::Null, self.link);
        if let Value::Object(map) = &mut saved {
            map.insert("instrument".to_owned(), serde_json::json!(self.own));
        }
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for DepthPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::WIDGET_DEPTH, self.shown(cx).short()),
            self.link,
            &self.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_DEPTH.into())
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

impl Render for DepthPanel {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let look = *self.appearance.read(cx);
        let colours = look.chart_colours();
        let (bid_ink, ask_ink) = (colours.up, colours.down);
        let shown = self.shown(cx);
        let Some(v) = self.view.as_ref() else {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        };
        let atm = self.market.read(cx).atm_strike();
        let mut choices = vec![(Instrument::Future, desk::FUTURE.to_owned())];
        if let Some(atm) = atm {
            choices.extend([
                (
                    Instrument::option(OptionKind::Call, atm),
                    format!("{} {}", desk::ATM, words::option_kind(OptionKind::Call)),
                ),
                (
                    Instrument::option(OptionKind::Put, atm),
                    format!("{} {}", desk::ATM, words::option_kind(OptionKind::Put)),
                ),
            ]);
        }
        let picker = h_flex()
            .gap_1()
            .children(
                choices
                    .into_iter()
                    .enumerate()
                    .map(|(i, (instrument, label))| {
                        let chosen = instrument == shown;
                        Button::new(("depth-pick", i))
                            .xsmall()
                            .when(chosen, |b| b.primary())
                            .when(!chosen, |b| b.ghost())
                            .selected(chosen)
                            .label(label)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.pick(instrument, cx);
                            }))
                    }),
            );
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let cell = |text: String| div().flex_1().min_w(px(44.)).child(text);
        let header = h_flex()
            .px_2()
            .py_1()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(cell(desk::ORDERS.to_owned()))
            .child(cell(glossary::QUANTITY.to_owned()).text_right())
            .child(cell(desk::BID.to_owned()).text_right())
            .child(cell(desk::ASK.to_owned()))
            .child(cell(glossary::QUANTITY.to_owned()))
            .child(cell(desk::ORDERS.to_owned()).text_right());
        let rows = v.rows.iter().map(|r| {
            // Each side's quantity as a bar behind its half, growing out
            // from the middle.
            let half = |fill: f32, ink: Hsla, from_right: bool| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .when(from_right, |d| d.right(relative(0.5)))
                    .when(!from_right, |d| d.left(relative(0.5)))
                    .w(relative(fill * 0.5))
                    .bg(ink.opacity(0.14))
            };
            h_flex()
                .relative()
                .px_2()
                .py_0p5()
                .gap_2()
                .text_sm()
                .font_family(numbers.clone())
                .child(half(r.bid_fill, bid_ink, true))
                .child(half(r.ask_fill, ask_ink, false))
                .child(cell(r.bid_orders.clone()).text_color(theme.muted_foreground))
                .child(cell(r.bid_quantity.clone()).text_right())
                .child(cell(r.bid.clone()).text_right().text_color(bid_ink))
                .child(cell(r.ask.clone()).text_color(ask_ink))
                .child(cell(r.ask_quantity.clone()))
                .child(
                    cell(r.ask_orders.clone())
                        .text_right()
                        .text_color(theme.muted_foreground),
                )
        });
        let totals = h_flex()
            .px_2()
            .py_1()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .child(
                v_flex()
                    .flex_1()
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(desk::TOTAL_BID),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_family(numbers.clone())
                            .text_color(bid_ink)
                            .child(v.total_bid.clone()),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .child(div().text_color(theme.muted_foreground).child(desk::SPREAD))
                    .child(
                        div()
                            .text_sm()
                            .font_family(numbers.clone())
                            .child(v.spread.clone()),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .items_end()
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child(desk::TOTAL_ASK),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_family(numbers.clone())
                            .text_color(ask_ink)
                            .child(v.total_ask.clone()),
                    ),
            );
        let share = v_flex()
            .px_2()
            .gap_0p5()
            .child(
                h_flex()
                    .h(px(6.))
                    .w_full()
                    .rounded_sm()
                    .overflow_hidden()
                    .child(div().h_full().w(relative(v.bid_share)).bg(bid_ink))
                    .child(div().h_full().flex_1().bg(ask_ink)),
            )
            .child(
                h_flex()
                    .text_xs()
                    .font_family(numbers.clone())
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().child(v.shares.0.clone()))
                    .child(v.shares.1.clone()),
            );
        let day = |label: &'static str, value: String| {
            v_flex()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().text_sm().font_family(numbers.clone()).child(value))
        };
        let change_ink = v.up.map(|u| if u { colours.up } else { colours.down });
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(desk::INSTRUMENT),
                    )
                    .child(picker),
            )
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .flex_wrap()
                    .gap_2()
                    .items_end()
                    .child(
                        v_flex().child(div().text_xs().child(v.name.clone())).child(
                            div()
                                .text_lg()
                                .font_family(numbers.clone())
                                .child(v.ltp.clone()),
                        ),
                    )
                    .child(
                        div()
                            .pb_0p5()
                            .text_sm()
                            .font_family(numbers.clone())
                            .when_some(change_ink, |d, ink| d.text_color(ink))
                            .child(v.change.clone()),
                    )
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .gap_3()
                            .child(day(desk::OPEN, v.open.clone()))
                            .child(day(desk::HIGH, v.high.clone()))
                            .child(day(desk::LOW, v.low.clone()))
                            .child(day(desk::PREV_CLOSE, v.prev_close.clone())),
                    ),
            )
            .child(
                v_flex()
                    .id("depth-book")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(header)
                    .children(rows)
                    .child(totals)
                    .child(share),
            )
            .into_any_element()
    }
}
