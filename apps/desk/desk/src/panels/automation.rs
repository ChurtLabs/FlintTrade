//! The automation widget, FlintTrade's own: the alerts of the saved scans,
//! what FlintTrade told lately, and what the engine runs.
//!
//! The saved scans' matches are worked out here on the market's candles
//! now. When the desk is signed in to the engine, the widget also counts
//! what the engine runs: the strategies on a schedule (or, with Python, its
//! uploaded ones) and the scan alerts that are on, read every [`POLL`], with
//! a button to the Automation window. The notices are
//! [`crate::automation_notices`]'s. Nothing here writes, and nothing here
//! places, changes or cancels an order.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]) the panel works out from the alerts and what was read.

use std::collections::BTreeMap;

use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Look, Page},
};
use flinttrade_view::automation::Automation;
use flinttrade_view::engine::{AutomationNotice, ScanAlertList, ScheduleList, StrategyList};
use flinttrade_view::words::automation as aw;
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    automation_notices::AutomationNews,
    automation_view::{self, ScanAlert},
    automation_window::told,
    engine::{
        EngineLink, POLL,
        client::{LinkError, Part},
    },
    page::{Builder, button, column},
    scan_view::ScanCache,
    screen_host::{self, Mount, ScreenPanel},
};

/// What the engine runs, as last read: the link generation it was read
/// with, and each part that was read.
struct EngineRead {
    generation: u64,
    strategies: Option<StrategyList>,
    schedules: Option<ScheduleList>,
    alerts: Option<ScanAlertList>,
}

/// The name the layout knows this panel by.
pub const NAME: &str = "Automation";

/// The most matches a scan alert names before it counts the rest.
const SHOWN_MATCHES: usize = 6;
/// The most notices shown: the rest are in the window.
const SHOWN_NOTICES: usize = 3;

/// The automation panel.
pub struct AutomationPanel {
    h: WidgetHandles,
    /// Each saved scan's matches, kept until the next candle closes.
    caches: BTreeMap<u32, ScanCache>,
    alerts: Vec<ScanAlert>,
    engine: Entity<EngineLink>,
    news: Entity<AutomationNews>,
    engine_read: Option<EngineRead>,
    engine_reading: Option<Task<()>>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl AutomationPanel {
    /// An automation widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let desk = Desk::global(cx).read(cx);
        let (engine, news) = (desk.engine.clone(), desk.automation_news.clone());
        let subs = vec![
            cx.observe(&h.market, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.watch, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
            cx.observe(&news, |_, _, cx| cx.notify()),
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
            news,
            engine_read: None,
            engine_reading: None,
            mount: None,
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

    /// Reads the engine's strategies, schedules and scan alerts, while signed
    /// in.
    fn read_engine(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        if self.engine_reading.is_some() {
            return;
        }
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let (client, session) = (&reader.client, &reader.session);
            let schedules = client.schedules(session)?;
            // An engine that keeps schedules has no uploaded strategies.
            let strategies = match &schedules {
                Some(_) => None,
                None => client.strategies(session)?.read().cloned(),
            };
            Ok::<_, LinkError>(EngineRead {
                generation,
                strategies,
                schedules: schedules.as_ref().and_then(Part::read).cloned(),
                alerts: client.scan_alerts(session)?.read().cloned(),
            })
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
                    Ok(read) => this.engine_read = Some(read),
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

impl EventEmitter<PanelEvent> for AutomationPanel {}
impl Focusable for AutomationPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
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

impl AutomationPanel {
    /// What the engine runs, when read with the session there is now.
    fn engine_summary(&self, cx: &App) -> Option<Vec<(&'static str, String)>> {
        let reader = self.engine.read(cx).reader()?;
        let read = self
            .engine_read
            .as_ref()
            .filter(|r| r.generation == reader.generation)?;
        Some(
            Automation {
                strategies: read.strategies.as_ref(),
                schedules: read.schedules.as_ref(),
                alerts: read.alerts.as_ref(),
                ..Automation::default()
            }
            .summary(),
        )
    }
}

/// The widget's page: the scan alerts, the newest of `notices` (the newest
/// first), and what the engine runs when it was read.
#[must_use]
pub fn page(
    alerts: &[ScanAlert],
    notices: &[AutomationNotice],
    engine: Option<&[(&'static str, String)]>,
) -> Page {
    let mut b = Builder::widget();
    b.heading(
        "alerts",
        &desk::SCAN_ALERTS.to_uppercase(),
        Some(alerts.len().to_string()),
    );
    if alerts.is_empty() {
        b.quiet("none", desk::NO_SCAN_ALERTS);
    }
    for alert in alerts {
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
        let id = format!("alert-{}", alert.id);
        b.heading(&id, &alert.name, Some(alert.matches.len().to_string()))
            .quiet(&format!("{id}-matches"), names.join(", "));
    }
    if !notices.is_empty() {
        b.rule("notices-rule")
            .heading("notices", &aw::NOTICES.to_uppercase(), None)
            .story(
                "notices-list",
                notices.iter().take(SHOWN_NOTICES).map(told).collect(),
            );
    }
    if let Some(summary) = engine {
        b.rule("engine-rule")
            .heading("engine", &aw::IN_ENGINE.to_uppercase(), None);
        let rows = summary
            .iter()
            .map(|(label, value)| {
                vec![Cell::plain(*label), Cell::toned(value.clone(), Tone::Muted)]
            })
            .collect();
        b.table(
            "engine-rows",
            Table {
                columns: vec![column("", 140.0, true), column("", 90.0, false)],
                rows,
            },
        )
        .controls(
            "engine-open",
            vec![button(OPEN_WINDOW, aw::OPEN, Look::Outline, false)],
        );
    }
    b.quiet("detail", desk::AUTOMATION_DETAIL);
    b.finish()
}

/// The press that opens the Automation window.
const OPEN_WINDOW: &str = "open-automation";

impl ScreenPanel for AutomationPanel {
    fn screen(&self, cx: &App) -> Screen {
        let engine = self.engine_summary(cx);
        Screen::Page(Box::new(page(
            &self.alerts,
            self.news.read(cx).known(),
            engine.as_deref(),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = action
            && id == OPEN_WINDOW
        {
            Desk::global(cx).update(cx, |d, cx| d.open_automation(cx));
        }
    }
}

impl Render for AutomationPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.h.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_AUTOMATION,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_desk_core::instrument::Instrument;
    use flinttrade_screens::tracking::page::Part;

    fn texts(page: &Page) -> Vec<String> {
        page.blocks
            .iter()
            .filter_map(|b| match &b.part {
                Part::Heading { text, .. } | Part::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn no_alerts_and_no_engine_say_so_and_offer_no_window() {
        let shown = page(&[], &[], None);
        assert!(shown.dense);
        let words = texts(&shown);
        assert!(words.contains(&desk::NO_SCAN_ALERTS.to_owned()));
        assert!(words.contains(&desk::AUTOMATION_DETAIL.to_owned()));
        assert!(!shown.blocks.iter().any(|b| b.id == "engine-open"));
    }

    #[::core::prelude::v1::test]
    fn an_alert_names_six_matches_and_counts_the_rest() {
        let alert = ScanAlert {
            id: 4,
            name: "RSI strong".to_owned(),
            matches: (0..8).map(Instrument::test_share).collect(),
        };
        let shown = page(std::slice::from_ref(&alert), &[], None);
        let matches = shown
            .blocks
            .iter()
            .find(|b| b.id == "alert-4-matches")
            .expect("the matches");
        let Part::Text { text, .. } = &matches.part else {
            panic!("a line");
        };
        assert_eq!(text.split(", ").count(), SHOWN_MATCHES + 1);
        assert!(text.ends_with("+2"));
    }

    #[::core::prelude::v1::test]
    fn what_the_engine_runs_comes_with_a_button_to_the_window() {
        let summary = [(aw::IN_ENGINE, "2".to_owned())];
        let shown = page(&[], &[], Some(&summary));
        let Some(Part::Controls { controls }) = shown
            .blocks
            .iter()
            .find(|b| b.id == "engine-open")
            .map(|b| &b.part)
        else {
            panic!("the button");
        };
        assert_eq!(
            controls[0],
            button(OPEN_WINDOW, aw::OPEN, Look::Outline, false)
        );
    }

    #[::core::prelude::v1::test]
    fn only_the_newest_three_notices_are_shown() {
        let notices: Vec<AutomationNotice> = (0..5)
            .rev()
            .map(|id| AutomationNotice {
                id,
                at: "2026-12-31T15:45:00+05:30".to_owned(),
                warning: false,
                title: format!("Number {id}"),
                body: String::new(),
            })
            .collect();
        let shown = page(&[], &notices, None);
        let list = shown.blocks.iter().find(|b| b.id == "notices-list");
        let Some(Part::Story { entries }) = list.map(|b| &b.part) else {
            panic!("the notices");
        };
        let titles: Vec<&str> = entries.iter().map(|e| e.what.as_str()).collect();
        assert_eq!(titles, ["Number 4", "Number 3", "Number 2"]);
    }
}
