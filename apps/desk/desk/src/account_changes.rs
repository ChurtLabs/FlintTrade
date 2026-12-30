//! What changed at the brokers while FlintTrade was not looking
//! ([`flinttrade_desk_core::held_since`]): read while the desk is signed in
//! to the engine, said once for each account, and listed in Settings,
//! Brokers. The engine keeps what it last saw; reading this asks no broker.

use std::time::Duration;

use flinttrade_desk_core::held_since;
use flinttrade_store::notices::Category;
use flinttrade_view::broker_held::AccountChanges;
use gpui_kit::*;

use crate::{
    engine::EngineLink,
    logbook,
    notices::{Event, Tone},
};

/// How often it is read. An account signed in later is compared then, so
/// the reading goes on.
const POLL: Duration = Duration::from_secs(30);

/// The last reading, and its loop.
pub struct ChangesRead {
    engine: Entity<EngineLink>,
    read: Option<AccountChanges>,
    reading: Option<Task<()>>,
    _poll: Task<()>,
    _sub: Subscription,
}

impl ChangesRead {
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
        // The first reading is not left to the next poll.
        let sub = cx.observe(&engine, |this, _, cx| {
            if this.read.is_none() {
                this.refresh(cx);
            }
        });
        Self {
            engine,
            read: None,
            reading: None,
            _poll: poll,
            _sub: sub,
        }
    }

    /// Every account signed in, as last read.
    #[must_use]
    pub fn rows(&self) -> Vec<held_since::Row> {
        self.read.as_ref().map(held_since::rows).unwrap_or_default()
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.account_changes(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(Some(now)) => this.take(now, cx),
                    // Nothing to say, or an engine that does not say it.
                    Ok(None) => {}
                    Err(error) => {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
            });
        }));
    }

    /// Takes a new reading and says what is new in it. The last one is kept
    /// through a sign-out, so that nothing is said twice.
    fn take(&mut self, now: AccountChanges, cx: &mut Context<'_, Self>) {
        for (title, detail) in held_since::notices(self.read.as_ref(), &now) {
            logbook::note("brokers: an account changed since it was last looked at");
            let event = Event::new(Category::Orders, Tone::Warning, title, detail);
            crate::app::say_in_main(event, cx);
        }
        if self.read.as_ref() != Some(&now) {
            self.read = Some(now);
            cx.notify();
        }
    }
}
