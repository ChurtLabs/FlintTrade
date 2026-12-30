//! Sending one question to the model in Unsloth Studio and waiting for its
//! whole answer: a strategy's draft ([`crate::draft_ask`]) and the morning
//! brief ([`crate::panels::brief`]).
//!
//! It goes to the Studio the desk is connected to, with the Assistant's
//! key, which can only chat and list models, and only at the address the
//! person was shown. The model has no tools, and nothing here can reach an
//! order.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use flinttrade_desk_core::draft_view::{Fault, LIMITS, Listening};
use flinttrade_studio::api::ChatRequest;
use flinttrade_studio::client::Client;
use flinttrade_studio::key::Access;
use flinttrade_view::assistant::{Problem, Reach};
use gpui_kit::BackgroundExecutor;

use crate::studio::{StudioRunner, chat::Conversation, chat::problem_of_stream, stream};

/// How often the answer is looked for.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// Stops an answer being written.
#[derive(Debug, Clone)]
pub struct Stopper(Arc<AtomicBool>);

impl Stopper {
    /// Stops it.
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// An answer on its way.
pub struct Answer {
    lands: Arc<Mutex<Option<Result<String, Fault>>>>,
    stop: Stopper,
}

impl Answer {
    /// What stops it.
    pub fn stopper(&self) -> Stopper {
        self.stop.clone()
    }

    /// The whole answer, or why there is none. One that was stopped is
    /// never given, even when it was whole by then.
    pub async fn wait(self, executor: &BackgroundExecutor) -> Result<String, Fault> {
        loop {
            executor.timer(LOOK_EVERY).await;
            let ready = self
                .lands
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(answer) = ready {
                return if self.stop.0.load(Ordering::Relaxed) {
                    Err(Fault::Stopped)
                } else {
                    answer
                };
            }
        }
    }
}

/// The loaded models.
pub fn models(conversation: &Conversation) -> Vec<String> {
    let loaded = conversation.models().iter().filter(|model| model.loaded);
    loaded.map(|model| model.id.clone()).collect()
}

/// The model to ask: the person's pick, else the Assistant's, else the
/// first.
pub fn model(conversation: &Conversation, picked: Option<&String>) -> Option<String> {
    let models = models(conversation);
    [picked.cloned(), conversation.status().model]
        .into_iter()
        .flatten()
        .find(|id| models.contains(id))
        .or_else(|| models.first().cloned())
}

/// Starts sending `request` to `runner`'s Studio at `address`, the one the
/// person was shown: it goes to no other.
///
/// # Errors
///
/// Why it was not sent.
pub fn start(
    runner: &StudioRunner,
    request: &ChatRequest,
    address: &str,
) -> Result<Answer, Problem> {
    let to = runner.address();
    if runner.reach() != Reach::Ready || to.base_url() != address {
        return Err(Problem::NotConnected);
    }
    let key = runner.key(Access::Inference).ok_or(Problem::NotConnected)?;
    let mut heard = Listening::to(request.model.clone());
    let request = Client::new(to.clone())
        .chat_stream(key, request)
        .map_err(|_| Problem::Forbidden)?;
    let answer = Answer {
        lands: Arc::default(),
        stop: Stopper(Arc::default()),
    };
    let (filled, stop) = (Arc::clone(&answer.lands), answer.stopper());
    // It may run for minutes, so it has a thread of its own.
    std::thread::Builder::new()
        .name("model-answer".to_owned())
        .spawn(move || {
            let ended = stream::stream(&to, request, LIMITS, &stop.0, |events| {
                heard.take(events);
            });
            let whole = match ended {
                Ok(ended) => heard.finish(ended),
                Err(failure) => Err(Fault::Studio(problem_of_stream(&failure))),
            };
            *filled.lock().unwrap_or_else(PoisonError::into_inner) = Some(whole);
        })
        .map_err(|_| Problem::Unreadable)?;
    Ok(answer)
}
