//! Asking an AI to draft a strategy FlintTrade has no reader for: the text
//! that would be sent, the button that sends it, and the wait for the
//! answer. It is a page of the Strategies window
//! ([`crate::strategies_window`]).
//!
//! Nothing leaves the desk before the person presses Send. Then the text
//! shown goes to the Unsloth Studio the desk is connected to, with the
//! Assistant's key, which can only chat and list models. FlintTrade checks
//! the answer ([`draft_view`]) and may ask at most
//! twice more, only at the same address. The model has no tools, and
//! nothing here starts a strategy or reaches an order.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use flinttrade_desk_core::draft_view::{self, Fault, LIMITS, Listening, Question, Reply};
use flinttrade_desk_core::import_view::{Draft, Origin, Reading};
use flinttrade_screens::tracking::{
    Tone,
    page::{Look, Part},
    script::{Finding, Findings, Line, Script},
};
use flinttrade_studio::client::Client;
use flinttrade_studio::key::Access;
use flinttrade_view::assistant::{Problem, Reach};
use flinttrade_view::words::strategies as w;
use gpui_kit::*;

use crate::{
    app::Desk,
    page::{Builder, button, tab},
    studio::{StudioRunner, chat::Conversation, chat::problem_of_stream, stream},
};

/// What this page's buttons start with.
pub const PREFIX: &str = "draft:";
const SEND: &str = "draft:send";
const STOP: &str = "draft:stop";
const MODEL: &str = "draft:model:";
const LINE: &str = "draft:line:";
/// Over the lines something was taken out of: a press changes nothing.
const HIDDEN: &str = "draft:hidden";
/// How tall the text is.
const TEXT_H: f32 = 380.0;
/// How often the answer is looked for.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// What a press left for the window to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wants {
    /// Nothing.
    Nothing,
    /// Open Unsloth Studio's window.
    Studio,
}

/// Opens Unsloth Studio's window.
const OPEN_STUDIO: &str = "draft:studio";

/// Where the asking stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// Nothing is being sent.
    Ready,
    /// This model is writing, for this many-th time.
    Writing(String, usize),
}

/// Where an answer lands once it is whole.
type Landing = Arc<Mutex<Option<Result<String, Fault>>>>;

/// A strategy an AI may draft. It sends [`Reading`] once the answer is in.
pub struct DraftAsk {
    runner: Entity<StudioRunner>,
    conversation: Entity<Conversation>,
    /// As it was made, to begin anew from.
    draft: Draft,
    step: Step,
    /// The model the person picked.
    picked: Option<String>,
    /// The line shown.
    shown: Option<usize>,
    fault: Option<Fault>,
    /// The Stop flag of the answer being written.
    cancel: Option<Arc<AtomicBool>>,
    work: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Reading> for DraftAsk {}

impl Drop for DraftAsk {
    fn drop(&mut self) {
        self.stop();
    }
}

impl DraftAsk {
    /// The page for `draft`. Nothing is sent.
    pub fn new(desk: &Entity<Desk>, draft: Draft, cx: &mut Context<'_, Self>) -> Self {
        let runner = desk.read(cx).studio.clone();
        let conversation = desk.read(cx).assistant.clone();
        conversation.update(cx, |conversation, cx| conversation.refresh(cx));
        let subs = vec![
            cx.observe(&runner, |_, _, cx| cx.notify()),
            cx.observe(&conversation, |_, _, cx| cx.notify()),
        ];
        Self {
            runner,
            conversation,
            shown: draft.hidden().first().copied(),
            draft,
            step: Step::Ready,
            picked: None,
            fault: None,
            cancel: None,
            work: None,
            _subs: subs,
        }
    }

    /// What the page shows.
    pub fn page(&self, b: &mut Builder, cx: &App) {
        let runner = self.runner.read(cx);
        View {
            draft: &self.draft,
            step: self.step.clone(),
            fault: self.fault.as_ref(),
            shown: self.shown,
            reach: runner.reach(),
            address: runner.address().base_url(),
            models: self.models(cx),
            model: self.model(cx),
        }
        .page(b);
    }

    /// The loaded models.
    fn models(&self, cx: &App) -> Vec<String> {
        let models = self.conversation.read(cx).models();
        let loaded = models.iter().filter(|model| model.loaded);
        loaded.map(|model| model.id.clone()).collect()
    }

    /// The one to ask: the person's pick, else the Assistant's, else the
    /// first.
    fn model(&self, cx: &App) -> Option<String> {
        let models = self.models(cx);
        let chat = self.conversation.read(cx).status().model;
        [self.picked.clone(), chat]
            .into_iter()
            .flatten()
            .find(|id| models.contains(id))
            .or_else(|| models.first().cloned())
    }

    /// Does what button `id` says.
    pub fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) -> Wants {
        if let Some(model) = id.strip_prefix(MODEL) {
            if self.step == Step::Ready {
                self.picked = Some(model.to_owned());
            }
        } else if let Some(line) = id.strip_prefix(LINE) {
            self.shown = line.parse().ok();
        } else if id == SEND {
            self.send(cx);
        } else if id == STOP {
            self.stop();
        } else if id == OPEN_STUDIO {
            return Wants::Studio;
        }
        cx.notify();
        Wants::Nothing
    }

    fn stop(&self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Sends the text to the model, once for one press.
    fn send(&mut self, cx: &mut Context<'_, Self>) {
        if self.step != Step::Ready {
            return;
        }
        let Some(model) = self.model(cx) else {
            return;
        };
        self.fault = None;
        let draft = self.draft.clone();
        let address = self.runner.read(cx).address().base_url();
        self.ask(draft, model, 1, &address, cx);
    }

    /// Asks `model` for `draft`, for the `ask`-th time.
    fn ask(
        &mut self,
        draft: Draft,
        model: String,
        ask: usize,
        address: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let question = draft.question();
        match self.start(question, &model, address, cx) {
            Ok(answer) => {
                self.step = Step::Writing(model.clone(), ask);
                let address = address.to_owned();
                self.work = Some(cx.spawn(async move |this, cx| {
                    let answer = loop {
                        cx.background_executor().timer(LOOK_EVERY).await;
                        let ready = answer.lock().unwrap_or_else(PoisonError::into_inner).take();
                        if let Some(answer) = ready {
                            break answer;
                        }
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.answered(draft, model, ask, &address, answer, cx);
                    });
                }));
            }
            Err(problem) => self.ended(Fault::Studio(problem)),
        }
        cx.notify();
    }

    /// Starts sending `question`; the answer lands in what is returned.
    fn start(
        &mut self,
        question: Question,
        model: &str,
        address: &str,
        cx: &App,
    ) -> Result<Landing, Problem> {
        let runner = self.runner.read(cx);
        let to = runner.address();
        // The person was shown one address, so it goes to no other.
        if runner.reach() != Reach::Ready || to.base_url() != address {
            return Err(Problem::NotConnected);
        }
        let key = runner.key(Access::Inference).ok_or(Problem::NotConnected)?;
        let request = Client::new(to.clone())
            .chat_stream(key, &draft_view::request(question, model))
            .map_err(|_| Problem::Forbidden)?;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        let answer = Landing::default();
        let filled = Arc::clone(&answer);
        let mut heard = Listening::to(model.to_owned());
        // It may run for minutes, so it has a thread of its own.
        std::thread::Builder::new()
            .name("strategy-draft".to_owned())
            .spawn(move || {
                let ended = stream::stream(&to, request, LIMITS, &cancel, |events| {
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

    /// Checks the model's answer: it is asked again, or the draft is done.
    fn answered(
        &mut self,
        mut draft: Draft,
        model: String,
        ask: usize,
        address: &str,
        answer: Result<String, Fault>,
        cx: &mut Context<'_, Self>,
    ) {
        let stopped = self
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed));
        match answer {
            _ if stopped => self.ended(Fault::Stopped),
            Err(fault) => {
                if fault == Fault::Studio(Problem::KeyRefused) {
                    self.runner.update(cx, |runner, cx| runner.key_refused(cx));
                }
                self.ended(fault);
            }
            Ok(answer) => match draft.read(&answer) {
                Reply::AskAgain(_) => return self.ask(draft, model, ask + 1, address, cx),
                Reply::Done(import) => {
                    self.step = Step::Ready;
                    self.cancel = None;
                    cx.emit(Reading::drafted(&self.draft, *import));
                }
            },
        }
        cx.notify();
    }

    fn ended(&mut self, fault: Fault) {
        self.step = Step::Ready;
        self.cancel = None;
        self.fault = Some(fault);
    }
}

/// What the page is drawn from.
struct View<'a> {
    draft: &'a Draft,
    step: Step,
    fault: Option<&'a Fault>,
    shown: Option<usize>,
    reach: Reach,
    address: String,
    models: Vec<String>,
    model: Option<String>,
}

impl View<'_> {
    fn page(&self, b: &mut Builder) {
        let from = Origin::Drafted(self.draft.source()).words();
        b.place("draft")
            .title("title", w::DRAFT_TITLE)
            .quiet("detail", w::draft_detail(from));
        let busy = matches!(self.step, Step::Writing(..));
        b.controls(
            "about",
            vec![button(
                crate::strategies_window::CHANGE,
                w::CHANGE_SCRIPT,
                Look::Outline,
                false,
            )],
        );
        b.quiet(
            "candle",
            w::draft_candle(&crate::strategies_window::candle_words(self.draft.candle())),
        );
        b.heading("sent", w::DRAFT_SENT, None);
        b.add(
            "script",
            Part::Script {
                script: Box::new(self.script()),
                height: TEXT_H,
            },
        );
        if self.draft.hidden().is_empty() {
            b.quiet("nothing-hidden", w::DRAFT_NOTHING_HIDDEN);
        }
        if let Some(fault) = self.fault {
            b.warning("fault", fault.sentence());
        }
        if let Step::Writing(model, ask) = &self.step {
            b.heading("writing", &w::draft_writing(model, *ask), None)
                .quiet("wait", w::DRAFT_WAIT)
                .controls(
                    "stop",
                    vec![button(STOP, w::DRAFT_STOP, Look::Outline, false)],
                );
            return;
        }
        let missing = match (self.reach, &self.model) {
            (Reach::Ready, Some(_)) => None,
            (Reach::Ready, None) => Some(Problem::NoModel),
            _ => Some(Problem::NotConnected),
        };
        if let (None, Some(model)) = (&missing, &self.model) {
            if self.models.len() > 1 {
                let models = self.models.iter();
                b.heading("models-title", w::DRAFT_MODEL, None).controls(
                    "models",
                    models
                        .map(|id| tab(&format!("{MODEL}{id}"), id, id == model))
                        .collect(),
                );
            }
            b.quiet("where", w::draft_where(&self.address)).controls(
                "send",
                vec![button(SEND, &w::draft_send(model), Look::Primary, busy)],
            );
        } else if let Some(problem) = missing {
            b.small("missing", problem.sentence(), Tone::Warn).controls(
                "studio",
                vec![button(
                    OPEN_STUDIO,
                    w::DRAFT_OPEN_STUDIO,
                    Look::Primary,
                    false,
                )],
            );
        }
    }

    /// The text as it is sent, with the lines something was taken out of.
    fn script(&self) -> Script {
        let hidden = self.draft.hidden();
        let lines: Vec<&str> = self.draft.text().lines().collect();
        let items = hidden.iter().map(|&at| Finding {
            id: format!("{LINE}{at}"),
            at: w::at_lines(at, at),
            text: lines
                .get(at.saturating_sub(1))
                .map(|line| line.trim().to_owned())
                .unwrap_or_default(),
            why: vec![w::DRAFT_HIDDEN_WHY.to_owned()],
            chosen: self.shown == Some(at),
        });
        let group = Findings {
            id: HIDDEN.to_owned(),
            title: w::DRAFT_HIDDEN.to_owned(),
            count: w::lines(hidden.len()),
            tone: Tone::Warn,
            open: true,
            items: items.collect(),
            more: None,
        };
        Script {
            lines: lines
                .iter()
                .enumerate()
                .map(|(index, line)| Line {
                    text: line.replace('\t', "    "),
                    tone: if hidden.contains(&(index + 1)) {
                        Tone::Warn
                    } else {
                        Tone::Plain
                    },
                })
                .collect(),
            shown: self.shown.and_then(|line| u32::try_from(line).ok()),
            groups: if hidden.is_empty() {
                Vec::new()
            } else {
                vec![group]
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_desk_core::import_view::{self, Answer, Ask};
    use flinttrade_screens::tracking::page::{Control, Page};
    use flinttrade_strategy::file::CandleSize;

    const METATRADER: &str =
        include_str!("../../../../crates/strategy-import/tests/draft/cross.mq5");

    fn draft(source: &str) -> Draft {
        let ask = Ask {
            source: source.to_owned(),
            platform: None,
            candle: CandleSize::Minutes(5),
            step: String::new(),
        };
        match import_view::read(&ask) {
            Ok(Answer::AskAi(draft)) => *draft,
            other => panic!("not a draft: {other:?}"),
        }
    }

    fn page(change: impl FnOnce(&mut View<'_>)) -> Page {
        let draft = draft(METATRADER);
        let mut view = View {
            draft: &draft,
            step: Step::Ready,
            fault: None,
            shown: None,
            reach: Reach::Ready,
            address: "http://127.0.0.1:8888".to_owned(),
            models: vec!["qwen".to_owned(), "gemma".to_owned()],
            model: Some("qwen".to_owned()),
        };
        change(&mut view);
        let mut b = Builder::window();
        view.page(&mut b);
        b.finish()
    }

    fn buttons(page: &Page) -> Vec<String> {
        let controls = page.blocks.iter().filter_map(|b| match &b.part {
            Part::Controls { controls } => Some(controls),
            _ => None,
        });
        controls
            .flatten()
            .filter_map(|control| match control {
                Control::Button { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn what_would_be_sent_is_shown_with_what_was_taken_out() {
        let shown = page(|_| {});
        let json = serde_json::to_string(&shown).expect("json");
        assert!(json.contains("http://127.0.0.1:8888"));
        assert!(json.contains(&w::draft_candle("5 min")));
        let script = shown.blocks.iter().find_map(|block| match &block.part {
            Part::Script { script, .. } => Some(script),
            _ => None,
        });
        let script = script.expect("the text");
        let text: Vec<&str> = script.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(text.len(), METATRADER.lines().count());
        assert_ne!(text[7], METATRADER.lines().nth(7).expect("line 8"));
        assert_eq!(script.lines[7].tone, Tone::Warn);
        assert_eq!(script.groups[0].items.len(), 1);
        assert_eq!(script.groups[0].items[0].at, "Line 8");
        assert_eq!(buttons(&shown), [crate::strategies_window::CHANGE, SEND]);
    }

    #[::core::prelude::v1::test]
    fn nothing_offers_to_send_without_studio_or_a_model() {
        let away = page(|view| view.reach = Reach::NotConnected);
        let none = page(|view| {
            view.models.clear();
            view.model = None;
        });
        for shown in [away, none] {
            assert_eq!(
                buttons(&shown),
                [crate::strategies_window::CHANGE, OPEN_STUDIO]
            );
        }
    }

    #[::core::prelude::v1::test]
    fn an_answer_being_written_can_be_stopped_and_not_sent_twice() {
        let step = Step::Writing("qwen".to_owned(), 2);
        let shown = page(|view| view.step = step);
        assert_eq!(buttons(&shown), [crate::strategies_window::CHANGE, STOP]);
    }

    #[::core::prelude::v1::test]
    fn it_can_chat_and_nothing_else() {
        let source = include_str!("draft_ask.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("Engine", "Link"),
            concat!("Access::", "Full"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }
}
