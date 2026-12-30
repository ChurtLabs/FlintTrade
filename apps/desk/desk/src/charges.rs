//! What the ticket's and the basket's orders will cost, asked of the engine
//! as they and the prices change: one question at a time, and none again
//! within [`GAP`]. The engine works it out from its own tables; no broker is
//! asked and no order waits for it.

use std::time::Duration;

use flinttrade_desk_core::charges::{Estimate, question};
use flinttrade_screens::tracking::charges::Charges;
use flinttrade_view::charges::{ChargeAnswer, ChargeQuestion};
use flinttrade_view::engine::route;
use flinttrade_view::words::charges as w;
use gpui_kit::{Context, Entity, Task};

use crate::engine::{EngineLink, client::Local, now_ist};
use crate::order_gate::DeskOrder;
use crate::panels::WidgetHandles;
use crate::practice_order::Ticket;

/// The least time between two questions.
const GAP: Duration = Duration::from_secs(1);

/// The estimate one widget shows.
pub struct Costs {
    engine: Entity<EngineLink>,
    wanted: Option<(ChargeQuestion, Vec<Ticket>)>,
    estimate: Estimate,
    /// The question on its way, and the gap after it.
    asking: Option<Task<()>>,
}

impl Costs {
    /// An estimate of nothing yet.
    pub fn new(engine: Entity<EngineLink>) -> Self {
        Self {
            engine,
            wanted: None,
            estimate: Estimate::default(),
            asking: None,
        }
    }

    /// Follows `orders`, as they would go now.
    pub fn follow(&mut self, h: &WidgetHandles, orders: &[DeskOrder], cx: &mut Context<'_, Self>) {
        let practice = h.practice.read(cx);
        let account = practice.live_account().map(|account| &account.id);
        let live = &h.market.read(cx).live;
        self.wanted = question(live, orders, practice.mode(), account, now_ist());
        let wanted = self.question().cloned();
        if self.estimate.follow(wanted.as_ref()) {
            cx.notify();
        }
        self.ask(cx);
    }

    fn question(&self) -> Option<&ChargeQuestion> {
        self.wanted.as_ref().map(|(question, _)| question)
    }

    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        if self.asking.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let wanted = self.question().cloned();
        let Some(asked) = self.estimate.next(wanted.as_ref()) else {
            return;
        };
        let body = serde_json::to_vec(&asked).unwrap_or_default();
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let (client, session) = (&reader.client, &reader.session);
            client.local::<ChargeAnswer>(session, route::CHARGES_ESTIMATE, Some(&body))
        });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Local::Told(answer)) => this.estimate.take(asked, Ok(answer)),
                    Ok(Local::Refused { why, .. }) => this.estimate.take(asked, Err(why)),
                    Ok(Local::NotThere) => {
                        this.estimate.take(asked, Err(w::NOT_THERE.to_owned()));
                    }
                    Err(error) => {
                        this.estimate.follow(None);
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                // The orders may have changed since.
                let wanted = this.question().cloned();
                this.estimate.follow(wanted.as_ref());
                cx.notify();
            });
            cx.background_executor().timer(GAP).await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                this.ask(cx);
            });
        }));
    }

    /// The lines to show: none while there is nothing to estimate.
    pub fn lines(&self) -> Charges {
        let Some((_, tickets)) = &self.wanted else {
            return Charges::default();
        };
        let shown = self.estimate.shown(tickets);
        let break_even = shown.break_even.map(|at| (w::BREAK_EVEN.to_owned(), at));
        let parts = Some(shown.parts).filter(|parts| !parts.is_empty());
        Charges {
            figures: std::iter::once((w::ESTIMATED.to_owned(), shown.total))
                .chain(break_even)
                .collect(),
            notes: parts.into_iter().chain(shown.notes).collect(),
        }
    }
}
