//! The automation widget, FlintTrade's own: the alerts of the saved scans
//! and what the engine runs.
//!
//! The scan alerts are the saved scans' matches on the market's candles
//! now, as the scanner works them out; the scanner reads only the test
//! market's candles, not the live prices yet, so there are none. When the desk is signed in to the engine, the
//! widget also shows what the engine runs: its uploaded strategies running
//! and its scan alerts on, read every [`POLL`] (`GET /api/v1/strategies`
//! and `GET /v1/scan-alerts`), with a button to the Automation window.
//! Those two reads write nothing. Nothing here places, changes or cancels
//! an order.

use std::collections::BTreeMap;

use flinttrade_view::automation::Automation;
use flinttrade_view::engine::{ScanAlertList, StrategyList};
use flinttrade_view::words::automation as aw;
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::Button,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    automation_view::{self, ScanAlert},
    engine::{EngineLink, POLL, client::LinkError},
    scan_view::ScanCache,
};

/// What the engine runs, as last read: the link generation it was read
/// with, and each part that was read.
struct EngineRead {
    generation: u64,
    strategies: Option<StrategyList>,
    alerts: Option<ScanAlertList>,
}

/// The name the layout knows this panel by.
pub const NAME: &str = "Automation";

/// The most matches a scan alert names before it counts the rest.
const SHOWN_MATCHES: usize = 6;

/// The automation panel.
pub struct AutomationPanel {
    h: WidgetHandles,
    /// Each saved scan's matches, kept until the next candle closes.
    caches: BTreeMap<u32, ScanCache>,
    alerts: Vec<ScanAlert>,
    engine: Entity<EngineLink>,
    engine_read: Option<EngineRead>,
    engine_reading: Option<Task<()>>,
    focus: FocusHandle,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl AutomationPanel {
    /// An automation widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let engine = Desk::global(cx).read(cx).engine.clone();
        let subs = vec![
            cx.observe(&h.market, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.watch, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
            cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
        ];
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.read_engine(cx)).is_err() {
                    break;
                }
            }
        });
        let mut panel = Self {
            h: h.clone(),
            caches: BTreeMap::new(),
            alerts: Vec::new(),
            engine,
            engine_read: None,
            engine_reading: None,
            focus: cx.focus_handle(),
            _poll: poll,
            _subs: subs,
        };
        panel.refresh(cx);
        panel.follow_engine(cx);
        panel
    }

    /// Reads the engine again when the session changed, and forgets what
    /// was read when there is none.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        match self.engine.read(cx).reader() {
            Some(reader) => {
                let current = self.engine_read.as_ref().map(|r| r.generation);
                if current != Some(reader.generation) && self.engine_reading.is_none() {
                    self.read_engine(cx);
                }
            }
            None => {
                if self.engine_read.take().is_some() {
                    cx.notify();
                }
                self.engine_reading = None;
            }
        }
    }

    /// Reads the engine's strategies and scan alerts, while signed in.
    fn read_engine(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        if self.engine_reading.is_some() {
            return;
        }
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let strategies = reader.client.strategies(&reader.session)?;
            let alerts = reader.client.scan_alerts(&reader.session)?;
            Ok::<_, LinkError>((strategies, alerts))
        });
        self.engine_reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.engine_reading = None;
                let link = this.engine.clone();
                if link.read(cx).reader().map(|r| r.generation) != Some(generation) {
                    return;
                }
                match result {
                    Ok((strategies, alerts)) => {
                        this.engine_read = Some(EngineRead {
                            generation,
                            strategies: strategies.read().cloned(),
                            alerts: alerts.read().cloned(),
                        });
                    }
                    Err(error) => {
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let scans = self.h.watch.read(cx).lists.scans.clone();
        let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
            if !self.alerts.is_empty() {
                self.alerts.clear();
                cx.notify();
            }
            return;
        };
        let caches = &mut self.caches;
        caches.retain(|id, _| scans.iter().any(|s| s.id == *id));
        let alerts = automation_view::scan_alerts(&scans, |scan| {
            caches
                .entry(scan.id)
                .or_default()
                .matches(scan, feed)
                .iter()
                .map(|m| m.instrument)
                .collect()
        });
        if alerts != self.alerts {
            self.alerts = alerts;
            cx.notify();
        }
    }
}

/// A section's heading with a count beside it.
fn heading(title: &'static str, count: String, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .px_2()
        .py_1()
        .gap_2()
        .items_center()
        .bg(theme.secondary)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().flex_1().child(title.to_uppercase()))
        .child(div().text_color(theme.muted_foreground).child(count))
}

impl EventEmitter<PanelEvent> for AutomationPanel {}
impl Focusable for AutomationPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for AutomationPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for AutomationPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_AUTOMATION,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_AUTOMATION.into())
    }
}

impl Render for AutomationPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let alerts =
            if self.alerts.is_empty() {
                vec![
                    div()
                        .px_2()
                        .py_1p5()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(desk::NO_SCAN_ALERTS)
                        .into_any_element(),
                ]
            } else {
                self.alerts
                    .iter()
                    .map(|alert| {
                        let mut names: Vec<String> = alert
                            .matches
                            .iter()
                            .take(SHOWN_MATCHES)
                            .map(|i| i.symbol())
                            .collect();
                        let more = alert.matches.len().saturating_sub(SHOWN_MATCHES);
                        if more > 0 {
                            names.push(format!("+{more}"));
                        }
                        v_flex()
                            .px_2()
                            .py_1()
                            .gap_0p5()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().text_color(theme.warning).child(
                                        gpui_kit::component::Icon::new(IconName::Bell).small(),
                                    ))
                                    .child(div().flex_1().text_sm().child(alert.name.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(alert.matches.len().to_string()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(names.join(", ")),
                            )
                            .into_any_element()
                    })
                    .collect()
            };
        let engine = self
            .engine
            .read(cx)
            .reader()
            .and_then(|reader| {
                self.engine_read
                    .as_ref()
                    .filter(|r| r.generation == reader.generation)
            })
            .map(|read| {
                let summary = Automation {
                    strategies: read.strategies.as_ref(),
                    alerts: read.alerts.as_ref(),
                    ..Automation::default()
                }
                .summary();
                let mut part = vec![heading(aw::IN_ENGINE, String::new(), cx).into_any_element()];
                part.extend(summary.into_iter().map(|(label, value)| {
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_xs()
                        .child(div().flex_1().child(label))
                        .child(div().text_color(theme.muted_foreground).child(value))
                        .into_any_element()
                }));
                part.push(
                    h_flex()
                        .px_2()
                        .py_1p5()
                        .child(
                            Button::new("automation-open-window")
                                .xsmall()
                                .outline()
                                .label(aw::OPEN)
                                .on_click(|_, _, cx| {
                                    Desk::global(cx).update(cx, |d, cx| d.open_automation(cx));
                                }),
                        )
                        .into_any_element(),
                );
                part
            });
        v_flex()
            .id("automation")
            .size_full()
            .overflow_y_scroll()
            .child(heading(
                desk::SCAN_ALERTS,
                self.alerts.len().to_string(),
                cx,
            ))
            .children(alerts)
            .when_some(engine, |this, engine| this.children(engine))
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::AUTOMATION_DETAIL),
            )
    }
}
