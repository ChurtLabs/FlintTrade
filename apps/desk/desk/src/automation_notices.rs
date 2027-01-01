//! What automation tells ([`flinttrade_view::engine::AutomationNotices`]):
//! scan matches, schedules, the day's report and warnings. Read while the
//! desk is signed in to an engine without Python, whether a widget shows
//! them or not, and each said once. Reading this asks no broker and no
//! exchange.

use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::notices::Category;
use flinttrade_view::engine::{AutomationNotice, AutomationNotices};
use flinttrade_view::system::engine_time;
use gpui_kit::*;

use crate::{
    engine::{EngineLink, client::Part},
    logbook,
    notices::{Event, Tone},
    widgets::WidgetKind,
};

/// How often they are read.
const POLL: Duration = Duration::from_secs(10);
/// How old one told while the desk was closed may be and still be said.
const STILL_NEWS: time::Duration = time::Duration::hours(24);
/// The most said at once after the desk was closed: the rest are in the
/// Automation window.
const MOST_MISSED: usize = 3;

/// The last reading and its loop.
pub struct AutomationNews {
    engine: Entity<EngineLink>,
    known: Vec<AutomationNotice>,
    /// The number of the newest one that was said or is old; `None` before
    /// the first reading.
    told: Option<u64>,
    generation: Option<u64>,
    /// This engine tells nothing: it has Python.
    never: bool,
    reading: Option<Task<()>>,
    _poll: Task<()>,
    _sub: Subscription,
}

impl AutomationNews {
    /// Follows `engine`'s session.
    pub fn new(engine: Entity<EngineLink>, cx: &mut Context<'_, Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this: &mut Self, cx| this.refresh(cx));
                if next.is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        });
        let sub = cx.observe(&engine, |this, engine, cx| {
            let now = engine.read(cx).reader().map(|r| r.generation);
            if now != this.generation {
                this.generation = now;
                this.known.clear();
                this.never = false;
                this.reading = None;
                this.refresh(cx);
                cx.notify();
            }
        });
        Self {
            engine,
            known: Vec::new(),
            told: None,
            generation: None,
            never: false,
            reading: None,
            _poll: poll,
            _sub: sub,
        }
    }

    /// What was told, the newest first.
    #[must_use]
    pub fn known(&self) -> &[AutomationNotice] {
        &self.known
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.never || self.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.automation_notices(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(Some(Part::Read(read))) => this.take(read, cx),
                    Ok(Some(_)) => {}
                    Ok(None) => this.never = true,
                    Err(error) => {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
            });
        }));
    }

    /// Takes a new reading and says what was told since the last one.
    fn take(&mut self, read: AutomationNotices, cx: &mut Context<'_, Self>) {
        let log = crate::app::Desk::global(cx).read(cx).notices.clone();
        let said = |one: &AutomationNotice, at: IstDateTime| {
            let history = &log.read(cx).history;
            history.shown(None).any(|kept| {
                kept.title == one.title && kept.body == one.body && kept.at_ms >= at.unix_millis()
            })
        };
        let new: Vec<Event> = news(&read.notices, self.told, crate::top_bar::now(), said)
            .into_iter()
            .map(|one| {
                let tone = if one.warning {
                    Tone::Warning
                } else {
                    Tone::Info
                };
                Event::new(Category::System, tone, one.title.clone(), one.body.clone())
                    .link(WidgetKind::Automation)
            })
            .collect();
        self.told = Some(read.notices.first().map_or(0, |one| one.id));
        for event in new {
            logbook::note("automation: one notice");
            crate::app::say_in_main(event, cx);
        }
        if self.known != read.notices {
            self.known = read.notices;
            cx.notify();
        }
    }
}

/// What is to be said of `notices` (the newest first), the oldest first.
/// `told` is the number of the newest one said. Before the first reading, or
/// when the numbers started again in another workspace, nothing is known of
/// them: then the newest few of the last day are said, unless the history
/// has them (`said`), so that one told while the desk was closed is not
/// missed.
fn news(
    notices: &[AutomationNotice],
    told: Option<u64>,
    now: IstDateTime,
    said: impl Fn(&AutomationNotice, IstDateTime) -> bool,
) -> Vec<&AutomationNotice> {
    let newest = notices.first().map_or(0, |one| one.id);
    let mut new: Vec<&AutomationNotice> = match told.filter(|told| newest >= *told) {
        Some(told) => notices.iter().take_while(|one| one.id > told).collect(),
        None => notices
            .iter()
            .filter(|one| {
                engine_time(&one.at).is_some_and(|at| {
                    now.as_offset() - at.as_offset() <= STILL_NEWS && !said(one, at)
                })
            })
            .take(MOST_MISSED)
            .collect(),
    };
    new.reverse();
    new
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    fn told(id: u64, at: &str) -> AutomationNotice {
        AutomationNotice {
            id,
            at: at.to_owned(),
            warning: false,
            title: format!("Number {id}"),
            body: String::new(),
        }
    }

    fn ids(new: &[&AutomationNotice]) -> Vec<u64> {
        new.iter().map(|one| one.id).collect()
    }

    #[::core::prelude::v1::test]
    fn each_is_said_once_the_oldest_first() {
        let now = IstDateTime::new(date!(2026 - 12 - 31), time!(16:00));
        let all = [
            told(9, "2026-12-31T15:45:00+05:30"),
            told(8, "2026-12-31T15:05:00+05:30"),
            told(7, "2026-12-31T10:00:00+05:30"),
        ];
        assert_eq!(ids(&news(&all, Some(7), now, |_, _| false)), [8, 9]);
        assert!(news(&all, Some(9), now, |_, _| false).is_empty());
        assert!(news(&[], None, now, |_, _| false).is_empty());
    }

    #[::core::prelude::v1::test]
    fn what_was_told_while_the_desk_was_closed_is_said_but_not_old_news_or_a_flood() {
        let now = IstDateTime::new(date!(2026 - 12 - 31), time!(16:00));
        let all = [
            told(9, "2026-12-31T15:45:00+05:30"),
            told(8, "2026-12-31T15:05:00+05:30"),
            told(7, "2026-12-31T14:05:00+05:30"),
            told(6, "2026-12-31T10:00:00+05:30"),
            told(5, "2026-12-29T10:00:00+05:30"),
        ];
        assert_eq!(ids(&news(&all, None, now, |_, _| false)), [7, 8, 9]);
        assert_eq!(ids(&news(&all[2..], None, now, |_, _| false)), [6, 7]);
        // The history has it.
        assert_eq!(
            ids(&news(&all[3..], None, now, |one, _| one.id == 6)),
            [0u64; 0]
        );
        // Another workspace's numbers start again.
        let other = [told(1, "2026-12-31T15:45:00+05:30")];
        assert_eq!(ids(&news(&other, Some(9), now, |_, _| false)), [1]);
    }
}
