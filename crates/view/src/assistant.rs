//! The Assistant's view model: a chat with a model in the Unsloth Studio
//! the desk is connected to, in words.
//!
//! The desk keeps one conversation, shown both in the Studio window's
//! Assistant tab and in the Assistant widget. Its entity fills the plain
//! types here ([`Turn`], [`ModelInfo`], [`ChatStatus`]) from what Studio
//! sends, and the functions here word them: the message rows, the status
//! line, the model rows and which buttons are live. This crate does not
//! depend on the Studio crate, so the desk maps its own types onto these.
//!
//! The Assistant reads and writes text only. It has no tools: nothing here
//! or in the desk lets it place, change or cancel an order, and it cannot
//! see the account. No key is ever part of anything here.

use crate::system::Tone;
use crate::words::assistant as w;

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    /// The person at the desk.
    You,
    /// The model.
    Assistant,
}

/// Why an answer, a model list, a load or an unload did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The desk is not connected to Studio, so it holds no key.
    NotConnected,
    /// No model is loaded for chat.
    NoModel,
    /// Studio did not accept the key; the desk has dropped it.
    KeyRefused,
    /// Studio said the key cannot do that.
    Forbidden,
    /// Nothing answered at Studio's address.
    NoAnswer,
    /// Studio stopped answering.
    TimedOut,
    /// The answer stopped part way.
    BrokeOff,
    /// The answer was longer than the desk reads.
    TooLarge,
    /// Studio answered in a way the desk cannot read.
    Unreadable,
    /// Another model than the one chosen answered: Studio answers a name
    /// it does not know with whatever is loaded. The answer is not shown.
    WrongModel(String),
    /// Studio's own words about what went wrong.
    StudioSaid(String),
}

impl Problem {
    /// The words for it, a whole sentence.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::NotConnected => w::NOT_CONNECTED.to_owned(),
            Self::NoModel => w::NO_MODEL.to_owned(),
            Self::KeyRefused => w::KEY_REFUSED.to_owned(),
            Self::Forbidden => w::FORBIDDEN.to_owned(),
            Self::NoAnswer => w::NO_ANSWER.to_owned(),
            Self::TimedOut => w::TIMED_OUT.to_owned(),
            Self::BrokeOff => w::BROKE_OFF.to_owned(),
            Self::TooLarge => w::TOO_LARGE.to_owned(),
            Self::Unreadable => w::UNREADABLE.to_owned(),
            Self::WrongModel(answered) => w::wrong_model(answered),
            Self::StudioSaid(detail) => w::studio_said(detail),
        }
    }
}

/// Where an answer stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnState {
    /// Complete.
    Done,
    /// The model is still writing it.
    Writing,
    /// Stopped with the Stop button.
    Stopped,
    /// It failed.
    Failed(Problem),
}

/// One message of the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    /// Who wrote it.
    pub speaker: Speaker,
    /// What it says so far.
    pub text: String,
    /// Where it stands; your own messages are always [`TurnState::Done`].
    pub state: TurnState,
}

impl Turn {
    /// A message you sent.
    #[must_use]
    pub fn yours(text: impl Into<String>) -> Self {
        Self {
            speaker: Speaker::You,
            text: text.into(),
            state: TurnState::Done,
        }
    }

    /// An answer the model has started to write.
    #[must_use]
    pub const fn writing() -> Self {
        Self {
            speaker: Speaker::Assistant,
            text: String::new(),
            state: TurnState::Writing,
        }
    }

    /// Whether it goes back to the model with the next message: your own
    /// messages, and answers with text that were not failures.
    #[must_use]
    pub fn goes_back(&self) -> bool {
        match self.speaker {
            Speaker::You => true,
            Speaker::Assistant => {
                !self.text.trim().is_empty()
                    && matches!(self.state, TurnState::Done | TurnState::Stopped)
            }
        }
    }
}

/// One message as the chat shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    /// `You` or `Assistant`.
    pub who: &'static str,
    /// Whether you wrote it, so it sits on the right.
    pub mine: bool,
    /// The text; empty while the first words are coming.
    pub text: String,
    /// A line under it: writing, stopped, or what went wrong.
    pub note: Option<String>,
    /// The note's tone.
    pub tone: Tone,
}

/// The conversation's rows, oldest first.
#[must_use]
pub fn message_rows(turns: &[Turn]) -> Vec<MessageRow> {
    turns
        .iter()
        .map(|turn| {
            let (note, tone) = match &turn.state {
                TurnState::Done => (None, Tone::Plain),
                TurnState::Writing => (Some(w::WRITING.to_owned()), Tone::Plain),
                TurnState::Stopped => (Some(w::STOPPED.to_owned()), Tone::Warn),
                TurnState::Failed(problem) => (Some(problem.sentence()), Tone::Bad),
            };
            MessageRow {
                who: match turn.speaker {
                    Speaker::You => w::YOU,
                    Speaker::Assistant => w::ASSISTANT,
                },
                mine: turn.speaker == Speaker::You,
                text: turn.text.clone(),
                note,
                tone,
            }
        })
        .collect()
}

/// One model in Studio, as Studio lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    /// Its id, which chat and load use.
    pub id: String,
    /// Whether it is in memory now.
    pub loaded: bool,
    /// Its quantisation, for a GGUF model.
    pub quant: Option<String>,
}

/// Whether the desk can reach Studio's Assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reach {
    /// Not connected: the desk holds no key.
    #[default]
    NotConnected,
    /// Checking the address and the key.
    Connecting,
    /// Connected: Studio took the key, which the desk holds in memory.
    Ready,
}

/// What the Assistant is busy with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Activity {
    /// Nothing.
    #[default]
    Idle,
    /// Asking Studio for its models.
    Listing,
    /// Loading this model.
    Loading(String),
    /// Unloading this model.
    Unloading(String),
    /// The model is writing an answer.
    Writing,
}

/// Everything the status line and the buttons go by.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatStatus {
    /// Whether Studio can be reached.
    pub reach: Reach,
    /// The model chat goes to, when one is chosen.
    pub model: Option<String>,
    /// Whether that model is loaded.
    pub model_loaded: bool,
    /// What it is busy with.
    pub activity: Activity,
    /// The last thing that went wrong outside an answer, such as a load.
    pub problem: Option<Problem>,
}

/// The status line over the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    /// What it says.
    pub text: String,
    /// Its tone.
    pub tone: Tone,
}

/// The status line: whether Studio can be reached, what is busy, the last
/// problem, then which model answers.
#[must_use]
pub fn status_line(status: &ChatStatus) -> StatusLine {
    let line = |text: String, tone| StatusLine { text, tone };
    match status.reach {
        Reach::NotConnected => return line(w::NOT_CONNECTED.to_owned(), Tone::Warn),
        Reach::Connecting => return line(w::CONNECTING.to_owned(), Tone::Plain),
        Reach::Ready => {}
    }
    match &status.activity {
        Activity::Loading(model) => return line(w::loading(model), Tone::Plain),
        Activity::Unloading(model) => return line(w::unloading(model), Tone::Plain),
        Activity::Listing => return line(w::LISTING.to_owned(), Tone::Plain),
        Activity::Writing | Activity::Idle => {}
    }
    if let Some(problem) = &status.problem {
        return line(problem.sentence(), Tone::Bad);
    }
    match (&status.model, status.model_loaded) {
        (Some(model), true) => line(w::ready(model), Tone::Good),
        _ => line(w::NO_MODEL.to_owned(), Tone::Warn),
    }
}

/// What the chat's buttons may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatButtons {
    /// Send is allowed.
    pub send: bool,
    /// Stop is allowed.
    pub stop: bool,
    /// New chat is allowed.
    pub new_chat: bool,
    /// Refresh the model list is allowed.
    pub refresh: bool,
}

/// Which chat buttons are live. Nothing is sent without a loaded model, or
/// while an answer is being written or a model loads.
#[must_use]
pub fn chat_buttons(status: &ChatStatus, has_text: bool, has_turns: bool) -> ChatButtons {
    let ready = status.reach == Reach::Ready;
    let writing = status.activity == Activity::Writing;
    let idle = status.activity == Activity::Idle;
    ChatButtons {
        send: ready && idle && has_text && status.model.is_some() && status.model_loaded,
        stop: writing,
        new_chat: has_turns && !writing,
        refresh: ready && idle,
    }
}

/// One model as the picker shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRow {
    /// Its id.
    pub id: String,
    /// `Loaded`, `Not loaded`, `Loading` or `Unloading`.
    pub state: &'static str,
    /// The quantisation, when Studio gives one.
    pub detail: Option<String>,
    /// The state's tone.
    pub tone: Tone,
    /// Whether chat goes to it.
    pub chosen: bool,
    /// Whether Use for chat is live.
    pub can_choose: bool,
    /// Whether Load is live.
    pub can_load: bool,
    /// Whether Unload is live.
    pub can_unload: bool,
}

/// The picker's rows, loaded models first, then by id.
#[must_use]
pub fn model_rows(models: &[ModelInfo], status: &ChatStatus) -> Vec<ModelRow> {
    let ready = status.reach == Reach::Ready;
    let idle = status.activity == Activity::Idle;
    let mut sorted: Vec<&ModelInfo> = models.iter().collect();
    sorted.sort_by(|a, b| b.loaded.cmp(&a.loaded).then_with(|| a.id.cmp(&b.id)));
    sorted
        .into_iter()
        .map(|model| {
            let (state, tone) = match &status.activity {
                Activity::Loading(id) if *id == model.id => (w::LOADING, Tone::Plain),
                Activity::Unloading(id) if *id == model.id => (w::UNLOADING, Tone::Plain),
                _ if model.loaded => (w::LOADED, Tone::Good),
                _ => (w::NOT_LOADED, Tone::Plain),
            };
            let chosen = status.model.as_deref() == Some(model.id.as_str());
            ModelRow {
                id: model.id.clone(),
                state,
                detail: model.quant.clone(),
                tone,
                chosen,
                can_choose: model.loaded && !chosen && status.activity != Activity::Writing,
                can_load: ready && idle && !model.loaded,
                can_unload: ready && idle && model.loaded,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(model: Option<&str>, loaded: bool) -> ChatStatus {
        ChatStatus {
            reach: Reach::Ready,
            model: model.map(str::to_owned),
            model_loaded: loaded,
            activity: Activity::Idle,
            problem: None,
        }
    }

    fn models() -> Vec<ModelInfo> {
        vec![
            ModelInfo {
                id: "unsloth/gemma-3-1b-it".to_owned(),
                loaded: false,
                quant: None,
            },
            ModelInfo {
                id: "unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned(),
                loaded: true,
                quant: Some("Q4_K_M".to_owned()),
            },
        ]
    }

    #[test]
    fn rows_name_the_speaker_and_say_where_an_answer_stands() {
        let turns = vec![
            Turn::yours("Which strike has the most open interest?"),
            Turn {
                speaker: Speaker::Assistant,
                text: "The 24,000 call.".to_owned(),
                state: TurnState::Done,
            },
            Turn::yours("And puts?"),
            Turn::writing(),
        ];
        let rows = message_rows(&turns);
        assert_eq!(rows.len(), 4);
        assert_eq!((rows[0].who, rows[0].mine), (w::YOU, true));
        assert_eq!((rows[1].who, rows[1].mine), (w::ASSISTANT, false));
        assert_eq!(rows[1].note, None);
        assert_eq!(rows[3].note.as_deref(), Some(w::WRITING));
        assert!(rows[3].text.is_empty());
    }

    #[test]
    fn stopped_and_failed_answers_say_so() {
        let stopped = Turn {
            speaker: Speaker::Assistant,
            text: "The 24,000".to_owned(),
            state: TurnState::Stopped,
        };
        let failed = Turn {
            speaker: Speaker::Assistant,
            text: String::new(),
            state: TurnState::Failed(Problem::StudioSaid("Model crashed".to_owned())),
        };
        let rows = message_rows(&[stopped, failed]);
        assert_eq!(rows[0].note.as_deref(), Some(w::STOPPED));
        assert_eq!(rows[0].tone, Tone::Warn);
        assert_eq!(rows[1].tone, Tone::Bad);
        assert_eq!(
            rows[1].note.as_deref(),
            Some("Unsloth Studio said: Model crashed.")
        );
    }

    #[test]
    fn only_real_answers_go_back_to_the_model() {
        assert!(Turn::yours("Hi").goes_back());
        assert!(!Turn::writing().goes_back());
        let mut turn = Turn::writing();
        turn.text = "Half an".to_owned();
        turn.state = TurnState::Stopped;
        assert!(turn.goes_back());
        turn.state = TurnState::Failed(Problem::BrokeOff);
        assert!(!turn.goes_back());
        turn.state = TurnState::Done;
        turn.text = "  ".to_owned();
        assert!(!turn.goes_back());
    }

    #[test]
    fn the_status_line_goes_by_reach_then_activity_then_model() {
        let mut s = ChatStatus::default();
        assert_eq!(status_line(&s).text, w::NOT_CONNECTED);
        assert_eq!(status_line(&s).tone, Tone::Warn);
        s.reach = Reach::Connecting;
        assert_eq!(status_line(&s).text, w::CONNECTING);

        let mut s = ready(None, false);
        assert_eq!(status_line(&s).text, w::NO_MODEL);
        s = ready(Some("unsloth/gemma-3-1b-it"), true);
        let line = status_line(&s);
        assert_eq!(line.text, "Ready: unsloth/gemma-3-1b-it");
        assert_eq!(line.tone, Tone::Good);

        s.activity = Activity::Loading("unsloth/gemma-3-1b-it".to_owned());
        assert!(
            status_line(&s)
                .text
                .starts_with("Loading unsloth/gemma-3-1b-it.")
        );
        s.activity = Activity::Idle;
        s.problem = Some(Problem::Forbidden);
        assert_eq!(status_line(&s).tone, Tone::Bad);
    }

    #[test]
    fn send_needs_a_loaded_model_and_quiet() {
        let s = ready(Some("m"), true);
        assert!(chat_buttons(&s, true, false).send);
        assert!(!chat_buttons(&s, false, false).send);
        assert!(!chat_buttons(&ready(Some("m"), false), true, false).send);
        assert!(!chat_buttons(&ready(None, false), true, false).send);

        let mut writing = s.clone();
        writing.activity = Activity::Writing;
        let b = chat_buttons(&writing, true, true);
        assert!(!b.send && b.stop && !b.new_chat && !b.refresh);

        let mut off = s;
        off.reach = Reach::NotConnected;
        let b = chat_buttons(&off, true, true);
        assert!(!b.send && !b.stop && b.new_chat && !b.refresh);
    }

    #[test]
    fn model_rows_put_loaded_first_and_gate_their_buttons() {
        let mut s = ready(Some("unsloth/Qwen3-4B-Instruct-2507-GGUF"), true);
        let rows = model_rows(&models(), &s);
        assert_eq!(rows[0].id, "unsloth/Qwen3-4B-Instruct-2507-GGUF");
        assert_eq!((rows[0].state, rows[0].tone), (w::LOADED, Tone::Good));
        assert_eq!(rows[0].detail.as_deref(), Some("Q4_K_M"));
        assert!(rows[0].chosen && !rows[0].can_choose && rows[0].can_unload);
        assert_eq!(rows[1].state, w::NOT_LOADED);
        assert!(rows[1].can_load && !rows[1].can_unload && !rows[1].can_choose);

        s.activity = Activity::Loading("unsloth/gemma-3-1b-it".to_owned());
        let rows = model_rows(&models(), &s);
        assert_eq!(rows[1].state, w::LOADING);
        assert!(rows.iter().all(|r| !r.can_load && !r.can_unload));

        s.activity = Activity::Idle;
        s.reach = Reach::NotConnected;
        assert!(
            model_rows(&models(), &s)
                .iter()
                .all(|r| !r.can_load && !r.can_unload)
        );
    }

    #[test]
    fn every_problem_reads_as_a_sentence() {
        for problem in [
            Problem::NotConnected,
            Problem::NoModel,
            Problem::KeyRefused,
            Problem::Forbidden,
            Problem::TimedOut,
            Problem::BrokeOff,
            Problem::TooLarge,
            Problem::Unreadable,
            Problem::StudioSaid("No model loaded".to_owned()),
            Problem::StudioSaid("Already ends.".to_owned()),
            Problem::StudioSaid(String::new()),
        ] {
            let sentence = problem.sentence();
            assert!(sentence.ends_with('.'), "{sentence}");
            assert!(!sentence.ends_with(".."), "{sentence}");
        }
    }
}
