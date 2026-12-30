//! What the broker would block for a basket's or a strategy's legs, asked of
//! the engine once they have stood still for a moment
//! ([`flinttrade_desk_core::basket_margin`]). It places nothing and holds no
//! order back.

use std::time::{Duration, Instant};

use flinttrade_desk_core::basket_margin::{Margins, Question, Shown};
use gpui_kit::{Context, Entity, Task};

use crate::basket::LegOrder;
use crate::engine::{EngineLink, client::Held, now_ist};
use crate::order_gate::DeskOrder;
use crate::panels::WidgetHandles;

/// How long the legs stand still before the broker is asked.
const SETTLED: Duration = Duration::from_millis(700);
/// The least time between two questions.
const GAP: Duration = Duration::from_secs(2);

/// The margin one widget shows.
pub struct Needed {
    engine: Entity<EngineLink>,
    wanted: Option<Question>,
    margins: Margins,
    /// When the last answer came.
    at: Option<Instant>,
    asking: Option<Task<()>>,
}

impl Needed {
    /// Nothing asked yet.
    pub fn new(engine: Entity<EngineLink>) -> Self {
        Self {
            engine,
            wanted: None,
            margins: Margins::default(),
            at: None,
            asking: None,
        }
    }

    /// Follows `orders`, as they would go now. Only a widget that is on the
    /// screen may call it: the broker counts every question.
    pub fn follow(&mut self, h: &WidgetHandles, orders: &[DeskOrder], cx: &mut Context<'_, Self>) {
        let account = h.practice.read(cx).live_account().cloned();
        let live = &h.market.read(cx).live;
        self.wanted = Question::of(live, orders, account.as_ref(), now_ist());
        if self.margins.follow(self.wanted.as_ref()) {
            cx.notify();
        }
        self.ask(cx);
    }

    /// [`Self::follow`] for a strategy's legs.
    pub fn follow_legs(
        &mut self,
        h: &WidgetHandles,
        legs: Vec<LegOrder>,
        cx: &mut Context<'_, Self>,
    ) {
        let orders: Vec<DeskOrder> = legs.into_iter().map(|leg| leg.order).collect();
        self.follow(h, &orders, cx);
    }

    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        let old = self.at.map(|at| at.elapsed());
        if self.asking.is_some() || self.wanted.is_none() || !self.margins.wants(old) {
            return;
        }
        self.asking = Some(cx.spawn(async move |this, cx| {
            // Lots are often pressed several times over: ask of the last.
            loop {
                let before = this.read_with(cx, |this, _| this.wanted.clone());
                cx.background_executor().timer(SETTLED).await;
                let after = this.read_with(cx, |this, _| this.wanted.clone());
                match (before, after) {
                    (Ok(Some(before)), Ok(Some(after))) if !before.same(&after) => {}
                    _ => break,
                }
            }
            let job = this.update(cx, |this, cx| {
                let asked = this.wanted.clone()?;
                let reader = this.engine.read(cx).reader()?;
                let generation = reader.generation;
                let of = asked.clone();
                let job = cx.background_executor().spawn(async move {
                    let (client, session) = (&reader.client, &reader.session);
                    client.basket_margin(session, &of.account, &of.orders)
                });
                Some((asked, generation, job))
            });
            if let Ok(Some((asked, generation, job))) = job {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    let held = result.unwrap_or_else(|error| {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                        Held::NoAnswer
                    });
                    this.margins.take(asked, held);
                    this.at = Some(Instant::now());
                    // The legs may have changed since.
                    this.margins.follow(this.wanted.as_ref());
                    cx.notify();
                });
            }
            cx.background_executor().timer(GAP).await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                this.ask(cx);
            });
        }));
    }

    /// What to show, when there is anything.
    pub fn shown(&self) -> Option<Shown> {
        self.margins.shown(self.wanted.as_ref())
    }
}
