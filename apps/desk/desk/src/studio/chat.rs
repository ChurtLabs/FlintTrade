//! The Assistant's one conversation with Studio.
//!
//! [`Conversation`] is one entity the desk keeps for its whole run, beside
//! the [`StudioRunner`]. The Studio window's Assistant tab and every
//! Assistant widget show it and drive it, so a message sent in one appears
//! in the others. It is kept in memory only: nothing is written to disk,
//! and New chat or closing the desk forgets it.
//!
//! What it sends, and with which key:
//!
//! - The model list and the chat go with the Assistant's key
//!   ([`Access::Inference`]), which Studio lets chat and list models only.
//! - Load and Unload go with the engine key ([`Access::Full`]).
//! - When Studio answers 401, the conversation tells the runner, which drops
//!   the key; the user connects again with a key made in Studio.
//!
//! What it never does: it has no tools, so a model's answer is only text to
//! show. Nothing here places, changes or cancels an order, talks to the
//! engine, or sees the account. Keys are never logged or shown.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use flinttrade_studio::api::{
    ChatMessage, ChatRequest, LoadRequest, LoadResponse, ModelList, Role, UnloadRequest,
};
use flinttrade_studio::client::{self, AnswerError, Client, Request, check_model};
use flinttrade_studio::key::Access;
use flinttrade_studio::sse::StreamEvent;
use flinttrade_view::assistant::{
    self as view, Activity, ChatStatus, ModelInfo, Problem, Reach, Speaker, Turn, TurnState,
};
use gpui_kit::*;

use super::StudioRunner;
use super::stream::{self, Ended, StreamFailure, StreamLimits};
use crate::engine::http::{self, Failure, Limits};
use crate::logbook;

/// What the model is told before the conversation: who it is and what it
/// cannot do. It has no tools, whatever it says.
const SYSTEM: &str = "You are the Assistant in FlintTrade, a trading desk for the Indian \
    markets. You read and write text only: you cannot see the user's account, and you cannot \
    place, change or cancel orders. Write in Indian English, with amounts in rupees, lakh and \
    crore, and times in IST. Say so when you are not sure.";

/// Listing models and unloading.
const QUICK: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(15),
    body: 1 << 20,
};

/// Loading a model: Studio may download it first.
const LOAD: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(30 * 60),
    body: 1 << 20,
};

/// How often an answer being written is shown.
const SHOW_EVERY: Duration = Duration::from_millis(50);

/// What the stream's thread hands the UI.
#[derive(Default)]
struct Inbox {
    events: Vec<StreamEvent>,
    ended: Option<Result<Ended, StreamFailure>>,
}

/// The Assistant's conversation.
pub struct Conversation {
    runner: Entity<StudioRunner>,
    turns: Vec<Turn>,
    models: Vec<ModelInfo>,
    chosen: Option<String>,
    activity: Activity,
    problem: Option<Problem>,
    /// The Stop flag of the answer being written.
    cancel: Option<Arc<AtomicBool>>,
    /// Bumped by New chat, so an answer from before it is thrown away.
    round: u64,
    /// The model the answer being written was asked of: every piece must
    /// come from it.
    asked: Option<String>,
    reach: Reach,
    _subs: Vec<Subscription>,
}

impl Conversation {
    /// An empty conversation on `runner`'s Studio. It lists the models once
    /// the desk is connected.
    pub fn new(runner: Entity<StudioRunner>, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![cx.observe(&runner, |this, runner, cx| {
            let reach = runner.read(cx).reach();
            this.follow(reach, cx);
        })];
        let reach = runner.read(cx).reach();
        Self {
            runner,
            turns: Vec::new(),
            models: Vec::new(),
            chosen: None,
            activity: Activity::Idle,
            problem: None,
            cancel: None,
            round: 0,
            asked: None,
            reach,
            _subs: subs,
        }
    }

    /// The Studio it talks to.
    pub const fn runner(&self) -> &Entity<StudioRunner> {
        &self.runner
    }

    /// The messages, oldest first.
    pub fn turns(&self) -> &[Turn] {
        &self.turns
    }

    /// The models Studio listed last.
    pub fn models(&self) -> &[ModelInfo] {
        &self.models
    }

    /// Everything the status line and buttons go by.
    pub fn status(&self) -> ChatStatus {
        let loaded = self.chosen.as_ref().is_some_and(|id| {
            self.models
                .iter()
                .any(|model| model.id == *id && model.loaded)
        });
        ChatStatus {
            reach: self.reach,
            model: self.chosen.clone(),
            model_loaded: loaded,
            activity: self.activity.clone(),
            problem: self.problem.clone(),
        }
    }

    fn follow(&mut self, reach: Reach, cx: &mut Context<'_, Self>) {
        if reach == self.reach {
            return;
        }
        let was = self.reach;
        self.reach = reach;
        match reach {
            Reach::Ready => {
                if was != Reach::Ready {
                    self.problem = None;
                    self.refresh(cx);
                }
            }
            Reach::NotConnected => {
                // The next Studio may be another one.
                self.models.clear();
                if matches!(self.activity, Activity::Loading(_) | Activity::Unloading(_)) {
                    self.activity = Activity::Idle;
                }
            }
            Reach::Connecting => {}
        }
        cx.notify();
    }

    /// Asks Studio for its models, with the Assistant's key.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.activity != Activity::Idle {
            return;
        }
        let Some(request) = self.build(Access::Inference, cx, |client, key| client.models(key))
        else {
            return;
        };
        self.activity = Activity::Listing;
        self.problem = None;
        cx.notify();
        self.exchange::<ModelList>(request, QUICK, cx, |this, answer, cx| {
            this.activity = Activity::Idle;
            match answer {
                Ok(list) => this.take_models(list),
                Err(problem) => this.refused(problem, cx),
            }
        });
    }

    fn take_models(&mut self, list: ModelList) {
        self.models = list
            .data
            .into_iter()
            .map(|entry| ModelInfo {
                id: entry.id,
                loaded: entry.loaded,
                quant: entry.quant,
            })
            .collect();
        let chosen_loaded = self.chosen.as_ref().is_some_and(|id| {
            self.models
                .iter()
                .any(|model| model.id == *id && model.loaded)
        });
        if !chosen_loaded {
            self.chosen = self
                .models
                .iter()
                .find(|model| model.loaded)
                .map(|model| model.id.clone());
        }
    }

    /// Sends the chat to `id`, a loaded model.
    pub fn choose(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.activity != Activity::Writing
            && self
                .models
                .iter()
                .any(|model| model.id == id && model.loaded)
        {
            self.chosen = Some(id.to_owned());
            cx.notify();
        }
    }

    /// Loads `id` into memory with the engine key, then chats with it.
    pub fn load(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.activity != Activity::Idle {
            return;
        }
        let quant = self
            .models
            .iter()
            .find(|model| model.id == id)
            .and_then(|model| model.quant.clone());
        let load = LoadRequest {
            model_path: id.to_owned(),
            max_seq_length: 0,
            load_in_4bit: true,
            gguf_variant: quant,
            ..LoadRequest::default()
        };
        let Some(request) = self.build(Access::Full, cx, |client, key| client.load(key, &load))
        else {
            return;
        };
        self.activity = Activity::Loading(id.to_owned());
        self.problem = None;
        cx.notify();
        self.exchange_with(
            client::read_settled::<LoadResponse>,
            request,
            LOAD,
            cx,
            |this, answer, cx| {
                this.activity = Activity::Idle;
                match answer {
                    Ok(loaded) => {
                        if let Some(model) = this.models.iter_mut().find(|m| m.id == loaded.model) {
                            model.loaded = true;
                        }
                        this.chosen = Some(loaded.model);
                        this.refresh(cx);
                    }
                    Err(problem) => this.refused(problem, cx),
                }
            },
        );
    }

    /// Takes `id` out of memory with the engine key.
    pub fn unload(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.activity != Activity::Idle {
            return;
        }
        let unload = UnloadRequest {
            model_path: id.to_owned(),
            ..UnloadRequest::default()
        };
        let Some(request) = self.build(Access::Full, cx, |client, key| client.unload(key, &unload))
        else {
            return;
        };
        self.activity = Activity::Unloading(id.to_owned());
        self.problem = None;
        cx.notify();
        let id = id.to_owned();
        let read = client::read_settled::<serde_json::Value>;
        self.exchange_with(read, request, QUICK, cx, move |this, answer, cx| {
            this.activity = Activity::Idle;
            match answer {
                Ok(_) => {
                    if let Some(model) = this.models.iter_mut().find(|m| m.id == id) {
                        model.loaded = false;
                    }
                    if this.chosen.as_deref() == Some(id.as_str()) {
                        this.chosen = None;
                    }
                    this.refresh(cx);
                }
                Err(problem) => this.refused(problem, cx),
            }
        });
    }

    /// Sends `text` to the chosen model with the Assistant's key and shows
    /// the answer as it is written. Returns whether it was sent.
    pub fn send(&mut self, text: &str, cx: &mut Context<'_, Self>) -> bool {
        let text = text.trim();
        let buttons = view::chat_buttons(&self.status(), !text.is_empty(), !self.turns.is_empty());
        if !buttons.send {
            return false;
        }
        let Some(model) = self.chosen.clone() else {
            return false;
        };
        let mut messages = vec![ChatMessage {
            role: Role::System,
            content: SYSTEM.to_owned(),
        }];
        messages.extend(
            self.turns
                .iter()
                .filter(|turn| turn.goes_back())
                .map(|turn| ChatMessage {
                    role: match turn.speaker {
                        Speaker::You => Role::User,
                        Speaker::Assistant => Role::Assistant,
                    },
                    content: turn.text.clone(),
                }),
        );
        messages.push(ChatMessage {
            role: Role::User,
            content: text.to_owned(),
        });
        let chat = ChatRequest {
            model: model.clone(),
            messages,
            stream: true,
            temperature: None,
            top_p: None,
            max_tokens: None,
            ..ChatRequest::default()
        };
        let Some(request) = self.build(Access::Inference, cx, |client, key| {
            client.chat_stream(key, &chat)
        }) else {
            return false;
        };
        self.asked = Some(model);
        self.turns.push(Turn::yours(text));
        self.turns.push(Turn::writing());
        self.activity = Activity::Writing;
        self.problem = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        self.stream(request, cancel, cx);
        cx.notify();
        true
    }

    /// Stops the answer being written; what was written stays.
    pub fn stop(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// Forgets the conversation, stopping any answer being written.
    pub fn new_chat(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if self.activity == Activity::Writing {
            self.activity = Activity::Idle;
        }
        self.round += 1;
        self.turns.clear();
        self.problem = None;
        cx.notify();
    }

    /// Builds a request with the desk's key for `access`; `None`, with the
    /// reason shown, when there is none.
    fn build(
        &mut self,
        access: Access,
        cx: &mut Context<'_, Self>,
        make: impl FnOnce(
            Client,
            &flinttrade_studio::key::ApiKey,
        ) -> Result<Request, client::BuildRefused>,
    ) -> Option<Request> {
        let runner = self.runner.read(cx);
        let client = Client::new(runner.address());
        let built = runner.key(access).map(|key| make(client, key));
        match built {
            Some(Ok(request)) => Some(request),
            Some(Err(refused)) => {
                logbook::note(&format!("assistant: request not built: {refused:?}"));
                self.problem = Some(Problem::Forbidden);
                cx.notify();
                None
            }
            None => {
                self.problem = Some(Problem::NotConnected);
                cx.notify();
                None
            }
        }
    }

    /// Sends one request off the UI thread and reads its answer as `T`.
    fn exchange<T: serde::de::DeserializeOwned + Send + 'static>(
        &mut self,
        request: Request,
        limits: Limits,
        cx: &mut Context<'_, Self>,
        then: impl FnOnce(&mut Self, Result<T, Problem>, &mut Context<'_, Self>) + 'static,
    ) {
        self.exchange_with(client::read::<T>, request, limits, cx, then);
    }

    /// As [`Self::exchange`], with the answer read by `read`: load and
    /// unload read theirs with [`client::read_settled`], since Studio may
    /// send a failure after it has already sent 200.
    fn exchange_with<T: Send + 'static>(
        &mut self,
        read: fn(u16, &[u8]) -> Result<T, AnswerError>,
        request: Request,
        limits: Limits,
        cx: &mut Context<'_, Self>,
        then: impl FnOnce(&mut Self, Result<T, Problem>, &mut Context<'_, Self>) + 'static,
    ) {
        let address = self.runner.read(cx).address();
        let answer = cx.background_executor().spawn(async move {
            match http::send_studio(&address, request, limits) {
                Ok(response) => {
                    read(response.status, &response.body).map_err(|error| problem_of_answer(&error))
                }
                Err(failure) => Err(problem_of_failure(&failure)),
            }
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                then(this, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Writes the answer in its own thread, since it may run for minutes,
    /// and shows what has come every [`SHOW_EVERY`].
    fn stream(&mut self, request: Request, cancel: Arc<AtomicBool>, cx: &mut Context<'_, Self>) {
        let address = self.runner.read(cx).address();
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let filled = Arc::clone(&inbox);
        let started = std::thread::Builder::new()
            .name("assistant-stream".to_owned())
            .spawn(move || {
                let ended = stream::stream(
                    &address,
                    request,
                    StreamLimits::ASSISTANT,
                    &cancel,
                    |events| {
                        filled
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .events
                            .extend(events);
                    },
                );
                filled.lock().unwrap_or_else(PoisonError::into_inner).ended = Some(ended);
            });
        if started.is_err() {
            self.finish(Err(StreamFailure::Broken("thread")), cx);
            return;
        }
        let round = self.round;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SHOW_EVERY).await;
                let (events, ended) = {
                    let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
                    (std::mem::take(&mut inbox.events), inbox.ended.take())
                };
                let finished = ended.is_some();
                let alive = this.update(cx, |this, cx| {
                    if this.round != round {
                        return;
                    }
                    this.take_events(events);
                    if let Some(ended) = ended {
                        this.finish(ended, cx);
                    }
                    cx.notify();
                });
                if finished || alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn answer(&mut self) -> Option<&mut Turn> {
        self.turns
            .last_mut()
            .filter(|turn| turn.speaker == Speaker::Assistant)
    }

    fn take_events(&mut self, events: Vec<StreamEvent>) {
        let asked = self.asked.clone();
        let Some(answer) = self.answer() else {
            return;
        };
        for event in events {
            if matches!(answer.state, TurnState::Failed(Problem::WrongModel(_))) {
                // Nothing more from another model is shown.
                return;
            }
            match event {
                StreamEvent::Chunk(chunk) => {
                    if let Some(asked) = &asked
                        && check_model(asked, &chunk.model).is_err()
                    {
                        answer.text.clear();
                        answer.state = TurnState::Failed(Problem::WrongModel(chunk.model));
                        continue;
                    }
                    if let Some(text) = chunk
                        .choices
                        .first()
                        .and_then(|choice| choice.delta.content.as_deref())
                    {
                        answer.text.push_str(text);
                    }
                }
                StreamEvent::Failed { message, .. } => {
                    answer.state = TurnState::Failed(Problem::StudioSaid(message));
                }
                StreamEvent::Done => {}
            }
        }
    }

    fn finish(&mut self, ended: Result<Ended, StreamFailure>, cx: &mut Context<'_, Self>) {
        self.activity = Activity::Idle;
        self.cancel = None;
        let refused_key = matches!(ended, Err(StreamFailure::Answer(AnswerError::Unauthorized)));
        let Some(answer) = self.answer() else {
            return;
        };
        if answer.state == TurnState::Writing {
            answer.state = match ended {
                Ok(Ended::Done) => TurnState::Done,
                Ok(Ended::Cancelled) => TurnState::Stopped,
                Ok(Ended::BrokeOff) => TurnState::Failed(Problem::BrokeOff),
                Err(failure) => TurnState::Failed(problem_of_stream(&failure)),
            };
        }
        if refused_key {
            self.key_refused(cx);
        }
    }

    fn refused(&mut self, problem: Problem, cx: &mut Context<'_, Self>) {
        if problem == Problem::KeyRefused {
            self.key_refused(cx);
        }
        self.problem = Some(problem);
    }

    /// Studio refused the key: the runner drops it.
    fn key_refused(&mut self, cx: &mut Context<'_, Self>) {
        self.runner.update(cx, |runner, cx| runner.key_refused(cx));
    }
}

fn problem_of_answer(error: &AnswerError) -> Problem {
    match error {
        AnswerError::Unauthorized => Problem::KeyRefused,
        AnswerError::Forbidden => Problem::Forbidden,
        AnswerError::NotFound(detail)
        | AnswerError::Refused { detail, .. }
        | AnswerError::Failed { detail, .. } => Problem::StudioSaid(detail.clone()),
        AnswerError::Unreadable(_) => Problem::Unreadable,
        AnswerError::WrongModel { answered, .. } => Problem::WrongModel(answered.clone()),
    }
}

const fn problem_of_failure(failure: &Failure) -> Problem {
    match failure {
        Failure::NotRunning | Failure::Secure => Problem::NoAnswer,
        Failure::TimedOut => Problem::TimedOut,
        Failure::Broken(_) => Problem::Unreadable,
        Failure::TooLarge => Problem::TooLarge,
    }
}

/// What to say when a stream could not be read.
pub fn problem_of_stream(failure: &StreamFailure) -> Problem {
    match failure {
        StreamFailure::NotRunning | StreamFailure::Secure => Problem::NoAnswer,
        StreamFailure::TimedOut => Problem::TimedOut,
        StreamFailure::Broken(_) | StreamFailure::Stream(_) => Problem::Unreadable,
        StreamFailure::TooLarge => Problem::TooLarge,
        StreamFailure::Answer(error) => problem_of_answer(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn refusals_become_plain_problems() {
        assert_eq!(
            problem_of_answer(&AnswerError::Unauthorized),
            Problem::KeyRefused
        );
        assert_eq!(
            problem_of_answer(&AnswerError::Refused {
                status: 400,
                detail: "No model loaded".to_owned()
            }),
            Problem::StudioSaid("No model loaded".to_owned())
        );
        assert_eq!(
            problem_of_stream(&StreamFailure::Answer(AnswerError::Forbidden)),
            Problem::Forbidden
        );
        assert_eq!(
            problem_of_stream(&StreamFailure::Stream(
                flinttrade_studio::sse::StreamError::NotText
            )),
            Problem::Unreadable
        );
        assert_eq!(problem_of_failure(&Failure::NotRunning), Problem::NoAnswer);
        assert_eq!(
            problem_of_answer(&AnswerError::WrongModel {
                asked: "a".to_owned(),
                answered: "b".to_owned()
            }),
            Problem::WrongModel("b".to_owned())
        );
    }

    #[::core::prelude::v1::test]
    fn the_model_is_told_it_cannot_trade() {
        assert!(SYSTEM.contains("cannot place, change or cancel orders"));
        assert!(SYSTEM.contains("IST"));
    }

    #[::core::prelude::v1::test]
    fn the_conversation_has_no_tools() {
        // The Assistant only chats: it builds no request but the model list,
        // chat, load and unload, and never reaches the engine.
        let source = include_str!("chat.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("Engine", "Link"),
            concat!("train", "_start"),
            concat!("tools", ":"),
            concat!("tool_", "choice"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
        let built = code.matches("|client, key|").count();
        assert_eq!(built, 4, "models, load, unload and chat");
    }
}
