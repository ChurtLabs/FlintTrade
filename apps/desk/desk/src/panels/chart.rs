//! The chart widget: candles of the future or one of its options,
//! with the chart's own drawing tools.
//!
//! A chart on a link colour shows what that colour follows: pick the call
//! on one Blue chart and every Blue chart shows the call. A chart that is
//! not linked keeps its own pick. In Practice with Upstox connected the
//! candles are the live one-minute candles ([`crate::live`]); in the tests
//! they come from the test market, where option candles are repriced from
//! the future's with the core's Black-76.

use std::rc::Rc;

use flinttrade_core::{Decimal, codes::OptionKind};
use flinttrade_ui::chart::{Chart, ChartEvent, Series, decimal};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk as words_desk, prices as prices_words},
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
    feed::OptionCandles,
    instrument::{Instrument, LinkBus},
    look::Appearance,
    market::Market,
    stats::FrameStats,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Chart";

/// The frame rate beside the chart's tools: `60 fps`.
#[must_use]
pub fn fps_label(fps: f32) -> String {
    let whole = if fps.is_finite() {
        fps.round() as i64
    } else {
        0
    };
    format!(
        "{} {}",
        en_in::number(Decimal::from(whole), 0),
        words_desk::FRAMES_PER_SECOND
    )
}

/// The instrument a chart saved, or the future.
#[must_use]
pub fn saved_instrument(saved: Option<&Value>) -> Instrument {
    saved
        .and_then(|v| v.get("instrument"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// What a chart draws for `instrument`, and whether the market has prices
/// for it. With none it draws an empty chart: never the candles of the
/// instrument it showed before, under the new symbol.
#[must_use]
pub fn series_for(
    market: &Market,
    instrument: Instrument,
    cache: &mut OptionCandles,
) -> (Series, bool) {
    match market.series(instrument, cache) {
        Some(series) => (series, true),
        None => (
            Series {
                bar_seconds: 60,
                ..Series::default()
            },
            false,
        ),
    }
}

/// A chart fed from the desk's market: the widget's chart and the
/// scalper's three are each one of these.
pub struct LiveChart {
    /// The chart itself.
    pub chart: Entity<Chart>,
    cache: OptionCandles,
    /// Whether the market had prices for what it shows.
    priced: bool,
}

impl LiveChart {
    /// A chart restored from `saved`, timed into `stats` when given.
    pub fn new(
        appearance: &Entity<Appearance>,
        saved: Option<&Value>,
        continuous: bool,
        stats: Option<Entity<FrameStats>>,
        cx: &mut App,
    ) -> Self {
        let look = *appearance.read(cx);
        let chart = cx.new(|cx| {
            let mut chart = Chart::new(look.chart_colours(), saved);
            chart.set_continuous(continuous);
            chart.set_text_scale(look.text_scale(), cx);
            if let Some(stats) = stats {
                let id = cx.entity_id().as_u64();
                chart.on_paint(Rc::new(move |started, finished, cx| {
                    stats.update(cx, |s, _| s.record_from(id, started, finished));
                }));
            }
            chart
        });
        Self {
            chart,
            cache: OptionCandles::default(),
            priced: false,
        }
    }

    /// Shows `instrument`'s candles from the market (the live prices, or
    /// the test market in the tests), or an empty chart while it has no
    /// prices for it ([`series_for`]).
    pub fn show(&mut self, market: &Entity<Market>, instrument: Instrument, cx: &mut App) {
        let (series, priced) = series_for(market.read(cx), instrument, &mut self.cache);
        self.priced = priced;
        self.chart.update(cx, |c, cx| c.set_series(series, cx));
    }

    /// Whether the market had prices for what it shows.
    #[must_use]
    pub const fn priced(&self) -> bool {
        self.priced
    }

    /// Follows a change of theme or text size.
    pub fn restyle(&self, look: Appearance, cx: &mut App) {
        self.chart.update(cx, |c, cx| {
            c.set_colours(look.chart_colours(), cx);
            c.set_text_scale(look.text_scale(), cx);
        });
    }

    /// The zoom and the drawings, to save.
    #[must_use]
    pub fn saved_state(&self, cx: &App) -> Value {
        self.chart.read(cx).saved_state()
    }
}

/// The chart widget.
pub struct ChartPanel {
    market: Entity<Market>,
    links: Entity<LinkBus>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    stats: Entity<FrameStats>,
    live: LiveChart,
    link: LinkColour,
    /// The chart's own pick, kept for when it is not linked.
    own: Instrument,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ChartPanel {
    /// A chart widget restored from `saved`, or a new one on `default_link`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        links: Entity<LinkBus>,
        save: Entity<SaveRequest>,
        stats: Entity<FrameStats>,
        continuous: bool,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let live = LiveChart::new(&appearance, saved, continuous, Some(stats.clone()), cx);
        let on_tick = cx.observe(&market, |this, _, cx| this.refresh(cx));
        let on_links = cx.observe(&links, |this, _, cx| this.refresh(cx));
        let on_look = cx.observe(&appearance, |this, appearance, cx| {
            let look = *appearance.read(cx);
            this.live.restyle(look, cx);
        });
        let on_change = cx.subscribe(&live.chart, |this, _, ev: &ChartEvent, cx| {
            if *ev == ChartEvent::Changed {
                this.save.update(cx, |_, cx| cx.notify());
            }
        });
        // The live prices stream what this chart shows, linked or not, and
        // stop once it closes.
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chart_shows(id, None, cx));
        })
        .detach();
        let mut this = Self {
            market,
            links,
            appearance,
            save,
            stats,
            live,
            link: super::saved_link(saved, default_link),
            own: saved_instrument(saved),
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_links, on_look, on_change],
        };
        // A chart joining a colour that follows nothing yet brings its own.
        if this
            .links
            .read(cx)
            .links
            .follow(this.link, Instrument::Future)
            == Instrument::Future
            && this.own != Instrument::Future
        {
            let (link, own) = (this.link, this.own);
            this.links.update(cx, |l, cx| l.set(link, own, cx));
        }
        this.refresh(cx);
        this
    }

    /// What the chart shows now.
    fn shown(&self, cx: &App) -> Instrument {
        self.links.read(cx).links.follow(self.link, self.own)
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        let id = cx.entity_id().as_u64();
        self.links
            .update(cx, |l, cx| l.chart_shows(id, Some(shown), cx));
        let fps = self.stats.read(cx).fps;
        self.live.show(&self.market, shown, cx);
        self.live
            .chart
            .update(cx, |c, cx| c.set_overlay(Some(fps_label(fps).into()), cx));
        cx.notify();
    }

    /// Shows `instrument`, on this chart's colour.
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
        // Leaving a colour keeps what it showed as the chart's own.
        self.own = self.shown(cx);
        self.link = link;
        self.refresh(cx);
        self.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn atm(&self, cx: &App) -> Option<u32> {
        self.market.read(cx).atm_strike()
    }
}

impl EventEmitter<PanelEvent> for ChartPanel {}
impl Focusable for ChartPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for ChartPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let mut saved = super::with_link(self.live.saved_state(cx), self.link);
        if let Value::Object(map) = &mut saved {
            map.insert("instrument".to_owned(), serde_json::json!(self.own));
        }
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for ChartPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(self.shown(cx).symbol(), self.link, &self.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(words_desk::CHART.into())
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
impl Render for ChartPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let shown = self.shown(cx);
        let market = self.market.read(cx);
        let (Some(atm), true) = (self.atm(cx), market.has_prices()) else {
            return super::empty_state(
                words_desk::NO_MARKET_DATA,
                words_desk::NO_MARKET_DATA_DETAIL,
                cx,
            )
            .into_any_element();
        };
        let price = match &market.feed {
            Some(feed) => Some(decimal(feed.price(shown))),
            None => market.live.live_quote(shown).map(|q| q.last),
        };
        let choices = [
            (Instrument::Future, words_desk::FUTURE.to_owned()),
            (
                Instrument::option(OptionKind::Call, atm),
                format!(
                    "{} {}",
                    words_desk::ATM,
                    words::option_kind(OptionKind::Call)
                ),
            ),
            (
                Instrument::option(OptionKind::Put, atm),
                format!(
                    "{} {}",
                    words_desk::ATM,
                    words::option_kind(OptionKind::Put)
                ),
            ),
        ];
        let picker = h_flex()
            .gap_1()
            .children(
                choices
                    .into_iter()
                    .enumerate()
                    .map(|(i, (instrument, label))| {
                        let chosen = instrument == shown;
                        Button::new(("chart-pick", i))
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
        let theme = cx.theme();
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
                            .child(words_desk::INSTRUMENT),
                    )
                    .child(picker)
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .child(format!(
                                "{} {}",
                                shown.short(),
                                price.map_or_else(
                                    || prices_words::NO_LIVE_PRICE.to_owned(),
                                    |p| en_in::rupees(p, 2)
                                )
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(self.live.priced(), |d| d.child(self.live.chart.clone()))
                    .when(!self.live.priced(), |d| {
                        d.flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(prices_words::NO_LIVE_PRICE)
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn the_frame_rate_reads_in_words() {
        assert_eq!(fps_label(59.6), "60 fps");
        assert_eq!(fps_label(f32::NAN), "0 fps");
        assert_eq!(fps_label(1234.0), "1,234 fps");
    }

    #[::core::prelude::v1::test]
    fn a_symbol_with_no_price_draws_an_empty_chart_not_the_last_ones() {
        use crate::live::book::{IdBook, testing::engine_answer};
        use flinttrade_core::ist::IstDateTime;
        use flinttrade_view::engine::PriceQuote;
        use time::{Date, Month, Time};

        let at = |m: u8| {
            IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 14).expect("day"),
                Time::from_hms(10, m, 0).expect("time"),
            )
        };
        let mut market = Market::empty();
        market.live.set_book(IdBook::from_engine(&engine_answer()));
        for (price, minute) in [("26100.05", 1), ("26110.00", 2)] {
            let quote = PriceQuote {
                instrument: "NFO:49229".to_owned(),
                detail: Some("last".to_owned()),
                snapshot: false,
                last_price: Some(price.parse().expect("price")),
                last_quantity: Some(75),
                last_traded_at: Some(at(minute)),
                previous_close: None,
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            };
            market.live.apply(&quote, at(minute));
        }
        let mut cache = OptionCandles::default();
        let (future, priced) = series_for(&market, Instrument::Future, &mut cache);
        assert!(priced);
        assert_eq!(future.candles.len(), 2);
        // The put has no quote yet: an empty chart, not the future's.
        let (put, priced) = series_for(&market, Instrument::Put { strike: 25_950 }, &mut cache);
        assert!(!priced);
        assert!(put.candles.is_empty());
        assert_eq!(put.bar_seconds, 60);
    }

    #[::core::prelude::v1::test]
    fn a_chart_remembers_its_instrument() {
        assert_eq!(saved_instrument(None), Instrument::Future);
        // A chart saved before it had a pick shows the future.
        assert_eq!(
            saved_instrument(Some(&json!({ "bar_w": 8.0, "drawings": {} }))),
            Instrument::Future
        );
        assert_eq!(
            saved_instrument(Some(
                &json!({ "instrument": { "kind": "put", "strike": 23950 } })
            )),
            Instrument::Put { strike: 23_950 }
        );
        assert_eq!(
            saved_instrument(Some(&json!({ "instrument": { "kind": "swap" } }))),
            Instrument::Future
        );
    }
}
