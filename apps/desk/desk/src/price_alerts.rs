//! The price alerts ([`flinttrade_view::price_alerts`]): read while the desk
//! is signed in to the engine, whether a widget shows them or not, and each
//! reached one said once. The engine watches the prices; reading this asks
//! no broker and no exchange.

use std::collections::BTreeSet;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::engine::client::{CompanyRead, Kept};
use flinttrade_store::notices::Category;
use flinttrade_view::price_alerts::{AlertChange, PriceAlert, PriceAlertList};
use flinttrade_view::words::price_alerts as w;
use gpui_kit::*;

use crate::{
    engine::EngineLink,
    logbook,
    notices::{Event, Tone},
    widgets::WidgetKind,
};

/// How often they are read.
const POLL: Duration = Duration::from_secs(5);
/// How old one that was reached while the desk was closed may be and still
/// be said.
const STILL_NEWS: time::Duration = time::Duration::hours(24);

/// The last reading, its loop, and the change on its way.
pub struct PriceAlerts {
    engine: Entity<EngineLink>,
    known: Option<CompanyRead<PriceAlertList>>,
    /// The reached ones that were said or are old; `None` before the first
    /// reading.
    told: Option<BTreeSet<u64>>,
    generation: Option<u64>,
    /// Why the last change was not made.
    refused: Option<String>,
    reading: Option<Task<()>>,
    /// The change on its way, and the one it removes.
    sending: Option<(Task<()>, Option<u64>)>,
    _poll: Task<()>,
    _sub: Subscription,
}

/// What a widget shows of them.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    /// The list; `None` while it is read for the first time.
    pub known: Option<&'a CompanyRead<PriceAlertList>>,
    /// Why the last change was not made.
    pub refused: Option<&'a str>,
    /// A change is on its way.
    pub busy: bool,
    /// The one being removed.
    pub removing: Option<u64>,
}

impl PriceAlerts {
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
                this.known = None;
                this.refused = None;
                this.reading = None;
                this.refresh(cx);
                cx.notify();
            }
        });
        Self {
            engine,
            known: None,
            told: None,
            generation: None,
            refused: None,
            reading: None,
            sending: None,
            _poll: poll,
            _sub: sub,
        }
    }

    /// What a widget shows.
    #[must_use]
    pub fn shown(&self) -> Shown<'_> {
        Shown {
            known: self.known.as_ref(),
            refused: self.refused.as_deref(),
            busy: self.sending.is_some(),
            removing: self.sending.as_ref().and_then(|(_, id)| *id),
        }
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        // A read from before a change says nothing of it.
        if self.reading.is_some() || self.sending.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.price_alerts(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(read) => this.take(read, cx),
                    Err(error) => {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                        // What was read before still shows.
                        if this.known.is_none() {
                            this.take(CompanyRead::Later, cx);
                        }
                    }
                }
            });
        }));
    }

    /// Sets or removes one, once. A second press waits for the answer.
    pub fn change(&mut self, change: &AlertChange, cx: &mut Context<'_, Self>) {
        if self.sending.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let removes = match change {
            AlertChange::Remove(id) => Some(*id),
            AlertChange::Add { .. } => None,
        };
        logbook::note(if removes.is_some() {
            "price alerts: asked to remove one"
        } else {
            "price alerts: asked to set one"
        });
        self.refused = None;
        self.reading = None;
        let change = change.clone();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.change_price_alert(&reader.session, &change) });
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.sending = None;
                match result {
                    Ok(Kept::Done(list)) => this.take(CompanyRead::Read(list), cx),
                    Ok(Kept::Refused(Some(why))) => this.refused = Some(why),
                    Ok(Kept::NotKept) => this.refused = Some(w::NEVER.to_owned()),
                    Ok(Kept::Refused(None) | Kept::Unknown) => {
                        this.refused = Some(w::NOT_SAVED.to_owned());
                    }
                    Err(error) => {
                        this.refused = Some(w::NOT_SAVED.to_owned());
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        });
        self.sending = Some((task, removes));
        cx.notify();
    }

    /// Takes a new reading and says what was reached since the last one.
    fn take(&mut self, read: CompanyRead<PriceAlertList>, cx: &mut Context<'_, Self>) {
        if let CompanyRead::Read(list) = &read {
            let desk = crate::app::Desk::global(cx);
            let log = desk.read(cx).notices.clone();
            let said = |body: &str| {
                let history = &log.read(cx).history;
                history.shown(None).any(|one| one.body == body)
            };
            let new = news(
                &list.alerts,
                self.told.as_ref(),
                crate::top_bar::now(),
                said,
            );
            let reached = list.alerts.iter().filter(|one| one.reached.is_some());
            self.told = Some(reached.map(|one| one.id).collect());
            for body in new {
                logbook::note("price alerts: one was reached");
                let event = Event::new(Category::System, Tone::Info, w::REACHED, body)
                    .link(WidgetKind::PriceAlerts);
                crate::app::say_in_main(event, cx);
            }
        }
        if self.known.as_ref() != Some(&read) {
            self.known = Some(read);
            cx.notify();
        }
    }
}

/// What is to be said of `alerts`, the oldest first. `told` are those said
/// already. Before the first reading nothing is known of them: then one
/// reached in the last day is said, unless the history has it (`said`), so
/// that one reached while the desk was closed is not missed.
fn news(
    alerts: &[PriceAlert],
    told: Option<&BTreeSet<u64>>,
    now: IstDateTime,
    said: impl Fn(&str) -> bool,
) -> Vec<String> {
    alerts
        .iter()
        .rev()
        .filter_map(|alert| {
            let at = alert.reached.as_ref()?.at;
            let body = alert.said()?;
            let new = match told {
                Some(told) => !told.contains(&alert.id),
                None => now.as_offset() - at.as_offset() <= STILL_NEWS && !said(&body),
            };
            new.then_some(body)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    fn alert(id: u64, reached: Option<&str>) -> PriceAlert {
        let reached = reached.map(|at| serde_json::json!({"at": at, "price": "100002"}));
        serde_json::from_value(serde_json::json!({
            "id": id, "exchange": "CRYPTO", "symbol": format!("COIN{id}"), "price": "100000",
            "rises": true, "reached": reached,
        }))
        .expect("alert")
    }

    #[::core::prelude::v1::test]
    fn a_reached_alert_is_said_once_and_one_missed_while_closed_too() {
        let now = IstDateTime::new(date!(2026 - 12 - 31), time!(9:00));
        let alerts = [
            alert(4, Some("2026-12-31T08:59:00+05:30")),
            alert(3, None),
            alert(2, Some("2026-12-31T03:10:00+05:30")),
            alert(1, Some("2026-12-29T03:10:00+05:30")),
        ];
        let coins = |said: &[String]| {
            let first = |text: &String| text.split(' ').next().unwrap_or_default().to_owned();
            said.iter().map(first).collect::<Vec<_>>()
        };
        // First reading: the last day's, but not what the history has.
        let first = news(&alerts, None, now, |_| false);
        assert_eq!(coins(&first), ["COIN2", "COIN4"]);
        let kept = news(&alerts, None, now, |body| body == first[0]);
        assert_eq!(coins(&kept), ["COIN4"]);
        // After it: whatever is newly reached.
        let told = BTreeSet::from([1, 2]);
        assert_eq!(coins(&news(&alerts, Some(&told), now, |_| true)), ["COIN4"]);
        let told = BTreeSet::from([1, 2, 4]);
        assert!(news(&alerts, Some(&told), now, |_| false).is_empty());
    }
}
