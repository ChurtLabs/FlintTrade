//! The decision model's connection for AI's orders: the only code that
//! speaks to both Unsloth Studio and the engine.
//!
//! While Studio is connected and a decision model is chosen, [`AiOrders`]
//! has Studio make the inference-only `FlintTrade orders` key and passes
//! Studio's own answer on to the engine
//! ([`flinttrade_desk_core::studio::orders`]), then revokes the order keys
//! FlintTrade made before. It asks the engine how the model stands and says
//! so when it goes down. It places no order and decides none, and it never
//! gives the engine the user's own key.

use std::time::{Duration, Instant};

use flinttrade_desk_core::studio::orders::{self, Act, For, Handing};
use flinttrade_store::notices::Category;
use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::ApiKeyCreate;
use flinttrade_studio::client::{self, Client};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::keys::{self, ApiKeyList};
use flinttrade_view::engine::DecisionLink;
use flinttrade_view::studio::Connection;
use flinttrade_view::system::Line;
use flinttrade_view::words::decision_model as w;
use gpui_kit::*;
use zeroize::Zeroizing;

use crate::engine::client::LinkError;
use crate::engine::http::{self, Limits};
use crate::engine::{EngineLink, Reader};
use crate::logbook;
use crate::notices::{Event, Tone};
use crate::studio::StudioRunner;
use crate::studio::decision::DecisionModels;

/// Making, listing and revoking a key.
const QUICK: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(10),
    body: 1 << 20,
};

/// How often the engine is asked how the model stands.
const BEAT: Duration = Duration::from_secs(5);

/// How long after a hand-over that failed the next one waits.
const AGAIN: Duration = Duration::from_mins(1);

/// What came of handing the connection over.
enum Handed {
    Taken(DecisionLink),
    NoKey,
    Refused,
}

/// The connection AI's orders use.
pub struct AiOrders {
    runner: Entity<StudioRunner>,
    models: Entity<DecisionModels>,
    engine: Entity<EngineLink>,
    /// How the engine says the model stands, with the session it was read
    /// in; `None` with no engine that has such a connection.
    link: Option<(u64, DecisionLink)>,
    /// The folder of the model's files, as saved with the settings.
    folder: String,
    /// What the engine was given last.
    handed: Option<For>,
    handing: Handing,
    /// When the last hand-over failed.
    failed_at: Option<(For, Instant)>,
    asking: Option<Task<()>>,
    _beat: Task<()>,
}

impl AiOrders {
    /// The connection of `runner`'s Studio and the model `models` chose, for
    /// the engine `engine` is signed in to.
    pub fn new(
        runner: Entity<StudioRunner>,
        models: Entity<DecisionModels>,
        engine: Entity<EngineLink>,
        folder: String,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                if this.update(cx, Self::keep_linked).is_err() {
                    break;
                }
            }
        });
        Self {
            runner,
            models,
            engine,
            link: None,
            folder,
            handed: None,
            handing: Handing::Done,
            failed_at: None,
            asking: None,
            _beat: beat,
        }
    }

    /// Whether AI's orders can go, for the tab.
    pub fn line(&self) -> Line {
        orders::line(self.link.as_ref().map(|(_, link)| link), self.handing)
    }

    /// How the model's files stand, for the tab; `None` for a model whose
    /// files FlintTrade can't check.
    pub fn files_line(&self, cx: &App) -> Option<Line> {
        let here = self.runner.read(cx).address().is_this_computer();
        orders::files_line(self.link.as_ref().map(|(_, link)| link), here)
    }

    /// Whether the engine can check the files here: only then a folder is
    /// asked for.
    pub fn takes_folder(&self, cx: &App) -> bool {
        self.files_line(cx).is_some() && self.runner.read(cx).address().is_this_computer()
    }

    /// Has the engine check the model's files in `folder`, again when it is
    /// the same one.
    pub fn check_files(&mut self, folder: String, cx: &mut Context<'_, Self>) {
        self.folder = folder;
        self.handed = None;
        self.failed_at = None;
        self.keep_linked(cx);
        cx.notify();
    }

    /// The Studio and model AI's orders should use now.
    fn wanted(&self, cx: &App) -> Option<For> {
        let runner = self.runner.read(cx);
        let model = self.models.read(cx).serving()?;
        let here = runner.address().is_this_computer();
        Some(For {
            round: runner.round(),
            folder: orders::folder_for(&model, &self.folder, here),
            model,
        })
    }

    /// Asks the engine how the model stands, says so when it went down, and
    /// puts the connection right.
    fn keep_linked(&mut self, cx: &mut Context<'_, Self>) {
        if self.asking.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            if self.link.take().is_some() {
                cx.notify();
            }
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.decision_link(&reader.session) });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Ok(link) => this.read(generation, link, cx),
                    Err(error) => this.lost(generation, &error, cx),
                }
                cx.notify();
            });
        }));
    }

    fn lost(&mut self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>) {
        self.link = None;
        self.engine
            .update(cx, |link, cx| link.read_failed(generation, error, cx));
    }

    fn read(&mut self, generation: u64, link: Option<DecisionLink>, cx: &mut Context<'_, Self>) {
        let before = self.link.take();
        let Some(link) = link else {
            return;
        };
        if let Some(why) = orders::went_down(before.as_ref().map(|(_, link)| link), &link) {
            logbook::note("decision model: down");
            crate::app::say_in_main(
                Event::new(
                    Category::Safety,
                    Tone::Warning,
                    w::DOWN,
                    format!("{why} {}", w::DOWN_MEANS),
                ),
                cx,
            );
        }
        // Another model was chosen in Studio's own window: read which.
        let other = |link: &DecisionLink| link.state.as_deref() == Some("wrong_model");
        if other(&link) && !before.as_ref().is_some_and(|(_, link)| other(link)) {
            self.models.update(cx, DecisionModels::refresh);
        }
        let wanted = self.wanted(cx);
        let left = self.runner.read(cx).connection() == Connection::NotConnected;
        let act = orders::act(&link, wanted.as_ref(), self.handed.as_ref(), left);
        self.link = Some((generation, link));
        match (act, wanted) {
            (Act::HandOver, Some(wanted)) => self.hand_over(wanted, cx),
            (Act::TakeBack, _) => self.take_back(cx),
            _ => self.handing = Handing::Done,
        }
    }

    /// Has Studio make the order key and gives it to the engine.
    fn hand_over(&mut self, wanted: For, cx: &mut Context<'_, Self>) {
        let waits = self
            .failed_at
            .as_ref()
            .is_some_and(|(failed, at)| *failed == wanted && at.elapsed() < AGAIN);
        let runner = self.runner.read(cx);
        let address = runner.address();
        let (false, Some(key), Some(reader)) = (
            waits,
            runner
                .key(Access::Full)
                .map(|key| key.for_access(Access::Full)),
            self.engine.read(cx).reader(),
        ) else {
            return;
        };
        self.handing = Handing::Now;
        let generation = reader.generation;
        let what = wanted.clone();
        let job = cx
            .background_executor()
            .spawn(async move { give(&reader, &address, &key, &what) });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                this.failed_at = Some((wanted.clone(), Instant::now()));
                this.handing = match answer {
                    Ok(Handed::Taken(link)) => {
                        logbook::note("decision model: connected for AI's orders");
                        this.link = Some((generation, link));
                        this.handed = Some(wanted);
                        this.failed_at = None;
                        Handing::Done
                    }
                    Ok(Handed::NoKey) => Handing::NoKey,
                    Ok(Handed::Refused) => Handing::Refused,
                    Err(error) => {
                        this.lost(generation, &error, cx);
                        Handing::Refused
                    }
                };
                cx.notify();
            });
        }));
    }

    /// The person disconnected Studio: the engine gives its key up too.
    fn take_back(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.take_back_studio(&reader.session) });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match answer {
                    Ok(Some(link)) => {
                        logbook::note("decision model: taken back from the engine");
                        this.handed = None;
                        this.link = Some((generation, link));
                    }
                    Ok(None) => {}
                    Err(error) => this.lost(generation, &error, cx),
                }
                cx.notify();
            });
        }));
    }
}

/// Has Studio at `address` make the order key with the user's `key`, and
/// passes its answer on to the engine as it came. The order keys made before
/// are revoked once the engine took the new one; one it refused is revoked
/// at once.
fn give(
    reader: &Reader,
    address: &StudioAddress,
    key: &ApiKey,
    what: &For,
) -> Result<Handed, LinkError> {
    let client = Client::new(address.clone());
    let made = client
        .create_key(key, &ApiKeyCreate::for_orders())
        .ok()
        .and_then(|request| http::send_studio(address, request, QUICK).ok());
    let Some(made) = made else {
        return Ok(Handed::NoKey);
    };
    let body = Zeroizing::new(made.body);
    let Ok(order_key) = client::read_created_key(made.status, &body) else {
        return Ok(Handed::NoKey);
    };
    let taken = reader.client.hand_over_studio(
        &reader.session,
        &address.base_url(),
        &what.model,
        what.folder.as_deref(),
        &body,
    );
    let revoke = |id: &str| {
        if let Ok(request) = client.revoke_key(key, id) {
            // One that stays is revoked after the next hand-over.
            let _ = http::send_studio(address, request, QUICK);
        }
    };
    match taken {
        Ok(Some(link)) => {
            let listed = client
                .keys(key)
                .ok()
                .and_then(|request| http::send_studio(address, request, QUICK).ok())
                .and_then(|a| client::read::<ApiKeyList>(a.status, &a.body).ok());
            for id in listed
                .iter()
                .flat_map(|list| keys::stale_order_keys(list, Some(order_key.id())))
            {
                revoke(&id);
            }
            Ok(Handed::Taken(link))
        }
        Ok(None) => {
            revoke(order_key.id());
            Ok(Handed::Refused)
        }
        // The engine may have taken it: the next hand-over clears it.
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    #[::core::prelude::v1::test]
    fn the_engine_gets_studios_answer_and_never_the_users_key() {
        let source = include_str!("ai_orders.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        // One key is made, for orders, and only FlintTrade's own are revoked.
        assert_eq!(
            code.matches(".create_key(key, &ApiKeyCreate::for_orders())")
                .count(),
            1
        );
        assert_eq!(code.matches("create_key(").count(), 1);
        assert_eq!(code.matches("client.revoke_key(key, id)").count(), 1);
        assert_eq!(code.matches("keys::stale_order_keys(").count(), 1);
        // Three requests to the engine: the read, the hand-over, the return.
        assert_eq!(code.matches(".decision_link(").count(), 1);
        assert_eq!(code.matches(".take_back_studio(").count(), 1);
        assert_eq!(code.matches(".hand_over_studio(").count(), 1);
        for banned in [
            concat!("order_", "gate"),
            concat!(".dec", "ide("),
            concat!(".bea", "rer("),
            concat!("place_", "order"),
            concat!("std::fs", "::write"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }
}
