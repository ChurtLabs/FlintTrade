//! Keeps the engine's decision model the one the user chose.
//!
//! [`OrderModel`] follows the Studio connection, the picker's model and the
//! engine's session. While all three are there it checks every [`POLL`]
//! that the engine has that model, and hands it over when it does not:
//! after connecting, after a change of model, and after the engine
//! restarted, since the engine keeps the connection in memory only
//! ([`flinttrade_desk_core::studio::order_link`]).
//!
//! Pressing Disconnect takes the connection back from the engine. Locking or
//! quitting the desk does not: the engine goes on asking the model.

use std::time::{Duration, Instant};

use flinttrade_desk_core::studio::order_link::{Fault, Synced, sync};
use flinttrade_studio::key::Access;
use flinttrade_view::assistant::Reach;
use flinttrade_view::decision_model::OrdersLink;
use flinttrade_view::studio::Connection;
use gpui_kit::*;

use super::StudioRunner;
use super::decision::DecisionModels;
use crate::engine::client::LinkError;
use crate::engine::{EngineLink, Reader};
use crate::logbook;

/// How often the engine is asked how its model stands.
const POLL: Duration = Duration::from_secs(10);

/// How long to wait before making another key for the same model, and before
/// asking an engine again that does not serve the route.
const PAUSE: Duration = Duration::from_secs(60);

/// The engine's decision model, as the desk keeps it.
pub struct OrderModel {
    runner: Entity<StudioRunner>,
    models: Entity<DecisionModels>,
    engine: Entity<EngineLink>,
    link: OrdersLink,
    /// Whether this desk handed the engine a connection.
    handed: bool,
    /// The address and model last tried, and until when not to again.
    tried: Option<(String, String, Instant)>,
    /// Until when an engine without the route is left alone.
    quiet_until: Option<Instant>,
    busy: bool,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl OrderModel {
    /// Follows `runner`'s Studio, `models`' choice and `engine`'s session.
    pub fn new(
        runner: Entity<StudioRunner>,
        models: Entity<DecisionModels>,
        engine: Entity<EngineLink>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let subs = vec![
            cx.observe(&runner, |this, _, cx| this.refresh(cx)),
            cx.observe(&models, |this, _, cx| this.refresh(cx)),
            cx.observe(&engine, |this, _, cx| this.refresh(cx)),
        ];
        Self {
            runner,
            models,
            engine,
            link: OrdersLink::Unknown,
            handed: false,
            tried: None,
            quiet_until: None,
            busy: false,
            _poll: poll,
            _subs: subs,
        }
    }

    /// Where the chosen model stands with the engine, for the tab.
    pub const fn link(&self) -> &OrdersLink {
        &self.link
    }

    fn show(&mut self, link: OrdersLink, cx: &mut Context<'_, Self>) {
        if self.link != link {
            self.link = link;
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.busy {
            return;
        }
        let reader = self.engine.read(cx).reader();
        let runner = self.runner.read(cx);
        if runner.connection() == Connection::NotConnected && self.handed {
            if let Some(reader) = reader {
                self.take_back(reader, cx);
            }
            return;
        }
        let ready = runner.reach() == Reach::Ready;
        let address = runner.address();
        let key = runner
            .key(Access::Full)
            .map(|key| key.for_access(Access::Full));
        let model = self.models.read(cx).in_use();
        let (true, Some(key), Some(model)) = (ready, key, model) else {
            self.show(OrdersLink::Unknown, cx);
            return;
        };
        let Some(reader) = reader else {
            self.quiet_until = None;
            self.show(OrdersLink::SignedOut, cx);
            return;
        };
        let now = Instant::now();
        if self.quiet_until.is_some_and(|until| now < until) {
            return;
        }
        let base = address.base_url();
        let may_hand_over = !self
            .tried
            .as_ref()
            .is_some_and(|(a, m, until)| *a == base && *m == model && now < *until);
        self.busy = true;
        let generation = reader.generation;
        let job = cx.background_executor().spawn({
            let model = model.clone();
            async move {
                sync(
                    &reader.client,
                    &reader.session,
                    &address,
                    &key,
                    &model,
                    may_hand_over,
                )
            }
        });
        cx.spawn(async move |this, cx| {
            let synced = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let pause = Instant::now() + PAUSE;
                match synced {
                    Ok(Synced::NotServed) => {
                        this.quiet_until = Some(pause);
                        this.show(OrdersLink::NotServed, cx);
                    }
                    Ok(Synced::Stands(stands)) => {
                        this.show(OrdersLink::of(stands.state.as_deref()), cx);
                    }
                    Ok(Synced::Waiting) => this.show(OrdersLink::Failed, cx),
                    Ok(Synced::HandedOver(stands)) => {
                        logbook::note(&format!("decision model: {model} handed to the engine"));
                        this.handed = true;
                        this.tried = Some((base, model, pause));
                        this.show(OrdersLink::of(stands.state.as_deref()), cx);
                    }
                    Err(fault) => {
                        logbook::note(&format!(
                            "decision model: not handed to the engine: {fault:?}"
                        ));
                        if let Fault::Engine(error) = &fault {
                            this.engine
                                .update(cx, |link, cx| link.read_failed(generation, error, cx));
                        }
                        this.tried = Some((base, model, pause));
                        this.show(OrdersLink::Failed, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn take_back(&mut self, reader: Reader, cx: &mut Context<'_, Self>) {
        self.busy = true;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.take_back_order_model(&reader.session) });
        cx.spawn(async move |this, cx| {
            let taken = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                // An engine that stopped has dropped it already; any other
                // failure is tried again at the next poll.
                if matches!(taken, Ok(_) | Err(LinkError::NotRunning)) {
                    logbook::note("decision model: taken back from the engine");
                    this.handed = false;
                    this.tried = None;
                }
                this.show(OrdersLink::Unknown, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn the_link_places_no_order_and_writes_nothing_down() {
        let source = include_str!("order_link.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        let core = include_str!("../../../core/src/studio/order_link.rs");
        for text in [code, core] {
            for banned in [
                concat!("order_", "gate"),
                concat!("place_practice", "_order"),
                concat!(".dec", "ide("),
                concat!("std::", "fs"),
            ] {
                assert!(!text.contains(banned), "{banned}");
            }
        }
        assert!(!core.contains(concat!("log", "book")));
        assert!(!core.contains(concat!("log", "::")));
    }
}
