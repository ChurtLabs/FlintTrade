//! The automation widget, FlintTrade's own: the strategies running, each
//! with its trigger and its alert, and the alerts of the saved scans.
//!
//! Demo runs no strategy: the strategies are made up and say so, and
//! pausing or resuming one only changes this list, which is saved with the
//! layout. The scan alerts are the saved scans' matches on the made-up
//! candles now, as the scanner works them out. Nothing here places,
//! changes or cancels an order.

use std::collections::BTreeMap;

use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::Button,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex, v_flex,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    automation_view::{self, DEMO_JOBS, Paused, ScanAlert},
    scan_view::ScanCache,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Automation";

/// The most matches a scan alert names before it counts the rest.
const SHOWN_MATCHES: usize = 6;

/// The automation panel.
pub struct AutomationPanel {
    h: WidgetHandles,
    paused: Paused,
    /// Each saved scan's matches, kept until the next candle closes.
    caches: BTreeMap<u32, ScanCache>,
    alerts: Vec<ScanAlert>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl AutomationPanel {
    /// An automation widget restored from `saved`, or a new one.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![
            cx.observe(&h.market, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.watch, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        ];
        let mut panel = Self {
            h: h.clone(),
            paused: Paused::from_value(saved),
            caches: BTreeMap::new(),
            alerts: Vec::new(),
            focus: cx.focus_handle(),
            _subs: subs,
        };
        panel.refresh(cx);
        panel
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let scans = self.h.watch.read(cx).lists.scans.clone();
        let feed = &self.h.market.read(cx).feed;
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

    fn toggle(&mut self, id: u32, cx: &mut Context<'_, Self>) {
        self.paused.toggle(id);
        self.h.save.update(cx, |_, cx| cx.notify());
        cx.notify();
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
        let saved = serde_json::json!({ "paused": self.paused.to_value() });
        state.info = PanelInfo::panel(super::with_link(saved, LinkColour::Unlinked));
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
        let up = self.h.appearance.read(cx).chart_colours().up;
        let jobs = DEMO_JOBS.iter().map(|job| {
            let paused = self.paused.is_paused(job.id);
            let id = job.id;
            v_flex()
                .px_2()
                .py_1p5()
                .gap_0p5()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_none().size(px(8.)).rounded_full().bg(if paused {
                            theme.muted_foreground
                        } else {
                            up
                        }))
                        .child(div().flex_1().min_w_0().text_sm().child(job.name)),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_grow(1.)
                                .text_xs()
                                .text_color(if paused { theme.muted_foreground } else { up })
                                .child(if paused {
                                    desk::JOB_PAUSED
                                } else {
                                    desk::JOB_RUNNING
                                }),
                        )
                        .child(
                            Button::new(("job-toggle", id))
                                .xsmall()
                                .outline()
                                .icon(if paused {
                                    IconName::Play
                                } else {
                                    IconName::Pause
                                })
                                .label(if paused { desk::RESUME } else { desk::PAUSE })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.toggle(id, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("{}: {}", desk::TRIGGER, job.trigger)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("{}: {}", desk::ALERT, job.alert)),
                )
        });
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
        v_flex()
            .id("automation")
            .size_full()
            .overflow_y_scroll()
            .child(heading(
                desk::RUNNING_STRATEGIES,
                format!("{} {} {}", self.paused.running(), desk::OF, DEMO_JOBS.len()),
                cx,
            ))
            .children(jobs)
            .child(heading(
                desk::SCAN_ALERTS,
                self.alerts.len().to_string(),
                cx,
            ))
            .children(alerts)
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
