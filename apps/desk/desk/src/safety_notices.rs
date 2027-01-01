//! Warnings from FlintTrade's makers about the version that runs, such as
//! one that is not safe to trade with. The engine fetches and proves them;
//! the desk reads them while it is signed in and says each once. Settings,
//! Updates shows them for as long as they hold.

use std::time::Duration;

use flinttrade_desk_core::{
    engine::client::Local,
    upkeep::{Part, Standing},
};
use flinttrade_store::notices::Category;
use flinttrade_view::{upkeep::SafetyNotice, words::upkeep as w};
use gpui_kit::*;

use crate::{
    engine::EngineLink,
    logbook,
    notices::{Event, Tone},
};

/// How often they are read.
const POLL: Duration = Duration::from_secs(60);

/// The ones that were said, and the loop that reads them.
pub struct SafetyNotices {
    engine: Entity<EngineLink>,
    said: Vec<String>,
    _poll: Task<()>,
}

impl SafetyNotices {
    /// Follows `engine`'s session.
    pub fn new(engine: Entity<EngineLink>, cx: &mut Context<'_, Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let reader = this.update(cx, |this: &mut Self, cx| this.engine.read(cx).reader());
                let Ok(reader) = reader else { break };
                if let Some(reader) = reader {
                    let job = cx.background_executor().spawn(async move {
                        Part::Updates.ask(&reader.client, &reader.session, None)
                    });
                    // Nothing is said of a failed read: the link shows it.
                    if let Ok(Local::Told(Standing::Updates(standing))) = job.await {
                        let _ = this.update(cx, |this, cx| this.take(standing.safety_notices, cx));
                    }
                }
                cx.background_executor().timer(POLL).await;
            }
        });
        Self {
            engine,
            said: Vec::new(),
            _poll: poll,
        }
    }

    fn take(&mut self, now: Vec<SafetyNotice>, cx: &mut Context<'_, Self>) {
        let desk = crate::app::Desk::global(cx);
        let log = desk.read(cx).notices.clone();
        let new = unsaid(now, &mut self.said, |body| {
            let history = &log.read(cx).history;
            history.shown(None).any(|one| one.body == body)
        });
        for body in new {
            logbook::note("safety notices: one arrived");
            let event = Event::new(Category::Safety, Tone::Warning, w::SAFETY_NOTICE, body);
            crate::app::say_in_main(event, cx);
        }
    }
}

/// The words of those not said before, in this run or, by the history
/// (`known`), an earlier one.
fn unsaid(
    now: Vec<SafetyNotice>,
    said: &mut Vec<String>,
    known: impl Fn(&str) -> bool,
) -> Vec<String> {
    now.into_iter()
        .filter_map(|notice| {
            if said.contains(&notice.id) {
                return None;
            }
            said.push(notice.id);
            (!known(&notice.text)).then_some(notice.text)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn each_is_said_once() {
        let notice = |id: &str| SafetyNotice {
            id: id.to_owned(),
            text: format!("About {id}."),
        };
        let mut said = Vec::new();
        let first = unsaid(vec![notice("a"), notice("b")], &mut said, |body| {
            body == "About a."
        });
        assert_eq!(first, ["About b."]);
        let again = unsaid(vec![notice("b"), notice("c")], &mut said, |_| false);
        assert_eq!(again, ["About c."]);
    }
}
