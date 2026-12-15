//! The chart panel: the widget's chart on the made-up future.

use std::rc::Rc;

use flinttrade_core::Decimal;
use flinttrade_ui::chart::{Chart, ChartEvent};
use flinttrade_view::{en_in, words::desk as words};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::SaveRequest;
use crate::{look::Appearance, market::Market, stats::FrameStats};

/// The name the layout knows this panel by.
pub const NAME: &str = "Chart";

/// The chart panel.
pub struct ChartPanel {
    chart: Entity<Chart>,
    appearance: Entity<Appearance>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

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
        words::FRAMES_PER_SECOND
    )
}

impl ChartPanel {
    /// A chart panel restored from `saved`.
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        save: Entity<SaveRequest>,
        stats: Entity<FrameStats>,
        continuous: bool,
        saved: Option<&Value>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let look = *appearance.read(cx);
        let handle = appearance.clone();
        let series = market.read(cx).feed.series();
        let paint_stats = stats.clone();
        let chart = cx.new(|cx| {
            let mut chart = Chart::new(look.chart_colours(), saved);
            chart.set_continuous(continuous);
            chart.set_text_scale(look.text_scale(), cx);
            chart.set_series(series, cx);
            chart.on_paint(Rc::new(move |started, finished, cx| {
                paint_stats.update(cx, |s, _| s.record(started, finished));
            }));
            chart
        });
        let on_tick = {
            let chart = chart.clone();
            cx.observe(&market, move |_, market, cx| {
                let series = market.read(cx).feed.series();
                let fps = stats.read(cx).fps;
                chart.update(cx, |c, cx| {
                    c.set_series(series, cx);
                    c.set_overlay(Some(fps_label(fps).into()), cx);
                });
            })
        };
        let on_look = {
            let chart = chart.clone();
            cx.observe(&appearance, move |_, appearance, cx| {
                let look = *appearance.read(cx);
                chart.update(cx, |c, cx| {
                    c.set_colours(look.chart_colours(), cx);
                    c.set_text_scale(look.text_scale(), cx);
                });
            })
        };
        let on_change = cx.subscribe(&chart, move |_, _, ev: &ChartEvent, cx| {
            if *ev == ChartEvent::Changed {
                save.update(cx, |_, cx| cx.notify());
            }
        });
        Self {
            chart,
            appearance: handle,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look, on_change],
        }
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
        state.info = PanelInfo::panel(self.chart.read(cx).saved_state());
        state
    }
}
impl Panel for ChartPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(words::DEMO_INSTRUMENT, &self.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(words::CHART.into())
    }
}
impl Render for ChartPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        self.chart.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_frame_rate_reads_in_words() {
        assert_eq!(fps_label(59.6), "60 fps");
        assert_eq!(fps_label(f32::NAN), "0 fps");
        assert_eq!(fps_label(1234.0), "1,234 fps");
    }
}
