//! Settings, AI models: the user's AI providers, the AI of each job and
//! what this computer can run, through the engine (`/v1/ai/models`).
//!
//! A key goes into a masked box, is held in a wiped buffer ([`SecretEntry`])
//! until Connect, and is never read back. A model gets a job only after the
//! engine had one whole answer from it; a cloud one trades only once the
//! user accepted what its provider's rules say. Nothing here sends, changes
//! or cancels an order.

use flinttrade_desk_core::{
    ai_models::{self as ask, LIST, MOST_SHOWN, Told},
    helper::{self, NoteAct},
    upkeep::{Act, Value, body, sentence},
};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{Control, Field, Look},
};
use flinttrade_view::{
    ai_models::{
        AiComputer, AiModelList, AiModels, AiProvider, AiSeat, provider_name, reason, warning,
    },
    en_in,
    helper::AiMemory,
    system::engine_time,
    words::{ai_models as w, desk, helper as h, upkeep},
};
use gpui_kit::*;
use zeroize::Zeroize as _;

use super::{SettingsView, press, section_heading};
use crate::engine::{
    client::{Client, LinkError, Local, Session},
    entry::{Kind, SecretEntry},
};
use crate::page::{Builder, button, column};
use crate::settings_panel::Section;

/// The provider with a window of its own.
const STUDIO: &str = "local";

/// What the page's boxes and buttons post, after [`press::MODELS`].
mod id {
    pub const REFRESH: &str = "refresh";
    pub const CANCEL: &str = "cancel";
    pub const OPEN_STUDIO: &str = "open-studio";
    pub const CHOOSE: &str = "choose:";
    pub const USE_STUDIO: &str = "use-studio:";
    pub const FROM: &str = "from:";
    pub const MODEL: &str = "model:";
    pub const TYPED: &str = "typed";
    pub const FIND: &str = "find";
    pub const RULES: &str = "rules";
    pub const ACCEPT: &str = "accept";
    pub const CONNECT: &str = "connect:";
    pub const SEND: &str = "send";
    pub const DISCONNECT: &str = "disconnect:";
    pub const KEY: &str = "key";
    pub const ADDRESS: &str = "address";
    pub const NOTE: &str = "note";
    pub const KEEP: &str = "keep";
    pub const FORGET: &str = "forget:";
}

fn of(id: &str) -> String {
    format!("{}{id}", press::MODELS)
}

fn of_box(id: &str) -> String {
    format!("{}{id}", press::MODELS_FIELD)
}

/// A job an AI can have here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    /// Buy, sell or wait, for the agent.
    Chooser,
    /// The morning's news.
    Reader,
    /// The person's own questions.
    Helper,
}

impl Job {
    const ALL: [Self; 3] = [Self::Chooser, Self::Reader, Self::Helper];

    const fn code(self) -> &'static str {
        match self {
            Self::Chooser => "chooser",
            Self::Reader => "reader",
            Self::Helper => "helper",
        }
    }

    fn of(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|job| job.code() == code)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Chooser => w::CHOOSER,
            Self::Reader => w::READER,
            Self::Helper => w::HELPER,
        }
    }

    const fn about(self) -> &'static str {
        match self {
            Self::Chooser => w::CHOOSER_ABOUT,
            Self::Reader => w::READER_ABOUT,
            Self::Helper => w::HELPER_ABOUT,
        }
    }

    fn seat(self, all: &AiModels) -> Option<&AiSeat> {
        match self {
            Self::Chooser => all.chooser.as_ref(),
            Self::Reader => all.reader.as_ref(),
            Self::Helper => all.helper.as_ref(),
        }
    }

    /// Whether a model of `provider` may have this job.
    fn takes(self, provider: &AiProvider) -> bool {
        (provider.connected || provider.code == STUDIO) && (self != Self::Reader || provider.own)
    }
}

/// What the engine last answered.
#[derive(Default)]
enum Answer {
    /// Nothing yet.
    #[default]
    None,
    /// How everything stands.
    Told(Box<AiModels>),
    /// This engine has no such part.
    NotThere,
}

/// What the page is doing.
#[derive(Default)]
enum Doing {
    /// Showing how it stands.
    #[default]
    Nothing,
    /// Choosing the model of a job.
    Choosing {
        job: Job,
        /// The provider picked, and its models once they were read.
        from: Option<(String, Option<AiModelList>)>,
        /// Part of a model's name, or all of it.
        find: String,
    },
    /// Connecting a provider.
    Connecting {
        provider: String,
        address: String,
        key: SecretEntry,
    },
}

/// What was read and typed in AI models.
pub struct ModelsForm {
    shown: bool,
    /// The link generation [`Self::answer`] was read with.
    generation: Option<u64>,
    answer: Answer,
    /// What the AIs remember, once read.
    memory: Option<AiMemory>,
    /// The note being typed.
    typed: String,
    doing: Doing,
    /// Moves with each ask; an answer to an older one is dropped.
    turn: u64,
    /// An ask is on its way, with what it does in words.
    asking: Option<&'static str>,
    /// What the last act came to.
    note: Option<(String, Tone)>,
    /// Moves when the boxes should take their text again.
    reset: u64,
}

impl ModelsForm {
    pub fn new() -> Self {
        Self {
            shown: false,
            generation: None,
            answer: Answer::None,
            memory: None,
            typed: String::new(),
            doing: Doing::Nothing,
            turn: 0,
            asking: None,
            note: None,
            reset: 0,
        }
    }

    fn all(&self) -> Option<&AiModels> {
        match &self.answer {
            Answer::Told(all) => Some(all),
            _ => None,
        }
    }

    fn provider(&self, code: &str) -> Option<&AiProvider> {
        self.all()?.providers.iter().find(|one| one.code == code)
    }

    /// Leaves what was being done; a typed key is wiped.
    fn leave(&mut self) {
        self.doing = Doing::Nothing;
        self.reset += 1;
    }

    /// Takes the answer to an act, or to a read.
    fn take(&mut self, done: Option<&'static str>, local: Local<Told>) {
        match local {
            Local::Told(Told::All(all)) => {
                self.answer = Answer::Told(all);
                if let Some(words) = done {
                    self.note = Some((words.to_owned(), Tone::Good));
                    self.leave();
                }
            }
            Local::Told(Told::Page(all, memory)) => {
                self.answer = Answer::Told(all);
                self.memory = memory;
            }
            Local::Told(Told::Memory(memory)) => {
                self.memory = Some(memory);
                if done == Some(h::MEMORY_KEPT) {
                    self.typed.clear();
                    self.reset += 1;
                }
                self.note = done.map(|words| (words.to_owned(), Tone::Good));
            }
            Local::Told(Told::List(list)) => {
                if let Doing::Choosing {
                    from: Some((_, models)),
                    ..
                } = &mut self.doing
                {
                    *models = Some(list);
                }
            }
            Local::Refused { why, .. } => self.note = Some((sentence(&why), Tone::Bad)),
            Local::NotThere => self.answer = Answer::NotThere,
        }
    }
}

impl SettingsView {
    /// Reads the page once it is shown, and forgets it all when another is.
    pub(super) fn sync_models(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.section(cx) == Section::Models;
        if shown != self.models.shown {
            self.models = ModelsForm {
                shown,
                turn: self.models.turn + 1,
                reset: self.models.reset + 1,
                ..ModelsForm::new()
            };
        }
        self.follow_models(cx);
    }

    /// Follows the link: reads again when the session changed, and forgets
    /// what was read when there is none.
    pub(super) fn follow_models(&mut self, cx: &mut Context<'_, Self>) {
        if !self.models.shown {
            return;
        }
        let current = self
            .engine_link(cx)
            .read(cx)
            .reader()
            .map(|reader| reader.generation);
        if current == self.models.generation {
            return;
        }
        self.models.generation = current;
        self.models.answer = Answer::None;
        self.models.memory = None;
        self.models.typed.clear();
        self.models.note = None;
        self.models.asking = None;
        self.models.turn += 1;
        self.models.leave();
        if current.is_some() {
            self.ask_models(None, w::READING, None, cx);
        }
    }

    /// Drops what was typed when the desk locks.
    pub(super) fn lock_models(&mut self, cx: &Context<'_, Self>) {
        if self.models.shown && self.desk.read(cx).desk_lock.read(cx).is_locked() {
            self.models.leave();
        }
    }

    /// Reads the page, or does `act`: `doing` is said while it is done and
    /// `done` after it.
    fn ask_models(
        &mut self,
        act: Option<Act>,
        doing: &'static str,
        done: Option<&'static str>,
        cx: &mut Context<'_, Self>,
    ) {
        self.ask_engine(
            move |client, session| ask::ask(client, session, act.as_ref()),
            doing,
            done,
            cx,
        );
    }

    /// Changes what the AIs remember.
    fn note_act(&mut self, act: NoteAct, done: &'static str, cx: &mut Context<'_, Self>) {
        self.ask_engine(
            move |client, session| Ok(helper::memory(client, session, &act)?.map(Told::Memory)),
            h::MEMORY_BUSY,
            Some(done),
            cx,
        );
    }

    fn ask_engine(
        &mut self,
        how: impl FnOnce(&Client, &Session) -> Result<Local<Told>, LinkError> + Send + 'static,
        doing: &'static str,
        done: Option<&'static str>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.models.asking.is_some() {
            return;
        }
        let link = self.engine_link(cx);
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        self.models.turn += 1;
        self.models.asking = Some(doing);
        self.models.note = None;
        let turn = self.models.turn;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { how(&reader.client, &reader.session) });
        // Not kept: the engine goes on with a test whatever is shown here.
        cx.spawn(async move |this, cx| {
            let result: Result<Local<Told>, LinkError> = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.models.turn != turn {
                    return;
                }
                this.models.asking = None;
                match result {
                    Ok(local) => this.models.take(done, local),
                    Err(error) => {
                        this.models.note = Some((w::UNKNOWN.to_owned(), Tone::Bad));
                        let link = this.engine_link(cx);
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn models_act(
        &mut self,
        name: &'static str,
        fields: &[(&str, Value<'_>)],
        said: (&'static str, Option<&'static str>),
        cx: &mut Context<'_, Self>,
    ) {
        let act = Act {
            name,
            body: body(fields),
        };
        self.ask_models(Some(act), said.0, said.1, cx);
    }

    /// A box changed; a posted key is wiped.
    pub(super) fn models_typed(
        &mut self,
        box_id: &str,
        mut text: String,
        cx: &mut Context<'_, Self>,
    ) {
        match (&mut self.models.doing, box_id) {
            (Doing::Connecting { key, .. }, id::KEY) => {
                key.fill(text.trim());
                text.zeroize();
            }
            (Doing::Connecting { address, .. }, id::ADDRESS) => *address = text,
            (Doing::Choosing { find, .. }, id::FIND) => *find = text,
            (Doing::Nothing, id::NOTE) => self.models.typed = text,
            (_, id::KEY) => text.zeroize(),
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn press_models(&mut self, pressed: &str, cx: &mut Context<'_, Self>) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked() || self.models.asking.is_some() {
            return;
        }
        let (act, rest) = pressed
            .split_once(':')
            .map_or((pressed, ""), |(act, rest)| (&pressed[..=act.len()], rest));
        match act {
            id::REFRESH => self.ask_models(None, w::READING, None, cx),
            id::CANCEL => {
                self.models.leave();
                self.models.note = None;
            }
            id::OPEN_STUDIO => self.desk.update(cx, |d, cx| d.open_studio(cx)),
            id::CHOOSE => {
                if let Some(job) = Job::of(rest) {
                    self.models.leave();
                    self.models.note = None;
                    self.models.doing = Doing::Choosing {
                        job,
                        from: None,
                        find: String::new(),
                    };
                }
            }
            id::USE_STUDIO => {
                if let Some(job) = Job::of(rest) {
                    let fields = [("job", Value::Text(job.code()))];
                    self.models_act("job", &fields, (w::READING, Some(w::BACK_TO_STUDIO)), cx);
                }
            }
            id::FROM => {
                if let Doing::Choosing { from, find, .. } = &mut self.models.doing {
                    *from = Some((rest.to_owned(), None));
                    find.clear();
                    self.models.reset += 1;
                    let fields = [("provider", Value::Text(rest))];
                    self.models_act(LIST, &fields, (w::LISTING, None), cx);
                }
            }
            id::MODEL => self.test_model(rest, cx),
            id::TYPED => {
                if let Doing::Choosing { find, .. } = &self.models.doing {
                    let model = find.trim().to_owned();
                    self.test_model(&model, cx);
                }
            }
            id::RULES => {
                if let Some(rules) = self.rules()
                    && ask::may_open(&rules)
                {
                    cx.open_url(&rules);
                }
            }
            id::ACCEPT => self.accept_rules(cx),
            id::CONNECT => {
                if self.models.provider(rest).is_some_and(|one| one.open) {
                    self.models.leave();
                    self.models.note = None;
                    self.models.doing = Doing::Connecting {
                        provider: rest.to_owned(),
                        address: String::new(),
                        key: SecretEntry::new(Kind::Key),
                    };
                }
            }
            id::KEEP => {
                let text = self.models.typed.trim().to_owned();
                if !text.is_empty() {
                    let act = NoteAct::Add {
                        text,
                        from_ai: false,
                    };
                    self.note_act(act, h::MEMORY_KEPT, cx);
                }
            }
            id::FORGET => {
                if let Ok(id) = rest.parse() {
                    self.note_act(NoteAct::Forget(id), h::MEMORY_GONE, cx);
                }
            }
            id::SEND => self.connect_provider(cx),
            id::DISCONNECT => {
                let fields = [("provider", Value::Text(rest))];
                let said = (w::READING, Some(w::NOW_DISCONNECTED));
                self.models_act("disconnect", &fields, said, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn test_model(&mut self, model: &str, cx: &mut Context<'_, Self>) {
        if let Doing::Choosing {
            job,
            from: Some((provider, _)),
            ..
        } = &self.models.doing
            && !model.is_empty()
        {
            let (job, provider) = (job.code(), provider.clone());
            let fields = [
                ("job", Value::Text(job)),
                ("provider", Value::Text(&provider)),
                ("model", Value::Text(model)),
            ];
            self.models_act("job", &fields, (w::TESTING, Some(w::CHOSEN)), cx);
        }
    }

    fn connect_provider(&mut self, cx: &mut Context<'_, Self>) {
        let Doing::Connecting {
            provider,
            address,
            key,
        } = &self.models.doing
        else {
            return;
        };
        let (provider, address, key) = (provider.clone(), address.trim().to_owned(), key.copy());
        let mut fields = vec![("provider", Value::Text(&provider))];
        if !address.is_empty() {
            fields.push(("address", Value::Text(&address)));
        }
        if !key.is_empty() {
            fields.push(("key", Value::Secret(&key)));
        }
        let said = (w::CONNECTING, Some(w::NOW_CONNECTED));
        self.models_act("connect", &fields, said, cx);
    }

    /// The page with the rules of the provider picked, or of the one whose
    /// AI trades.
    fn rules(&self) -> Option<String> {
        let code = match &self.models.doing {
            Doing::Choosing {
                from: Some((provider, _)),
                ..
            } => provider,
            _ => &self.models.all()?.chooser.as_ref()?.provider,
        };
        let shown = self.models.provider(code)?.warning.as_ref()?;
        Some(shown.rules.clone())
    }

    fn accept_rules(&mut self, cx: &mut Context<'_, Self>) {
        let accepted = self.models.all().and_then(|all| {
            let code = all.chooser.as_ref()?.provider.clone();
            let shown = self.models.provider(&code)?.warning.clone()?;
            Some((code, shown))
        });
        if let Some((provider, shown)) = accepted {
            let fields = [
                ("provider", Value::Text(&provider)),
                ("code", Value::Text(&shown.code)),
                ("read_on", Value::Text(&shown.read_on)),
            ];
            self.models_act("accept", &fields, (w::READING, Some(w::ACCEPTED)), cx);
        }
    }

    /// The page.
    pub(super) fn models_page(&self, b: &mut Builder, cx: &App) {
        if self.engine_link(cx).read(cx).reader().is_none() {
            b.empty(
                "models-signed-out",
                upkeep::NEEDS_ENGINE,
                upkeep::NEEDS_ENGINE_DETAIL,
            )
            .controls(
                "models-open-system",
                vec![button(
                    press::OPEN_SYSTEM,
                    flinttrade_view::words::data::OPEN_SYSTEM,
                    Look::Primary,
                    false,
                )],
            );
            return;
        }
        blocks(b, &self.models);
    }
}

fn act(name: &str, label: &str, look: Look, form: &ModelsForm) -> Control {
    button(&of(name), label, look, form.asking.is_some())
}

/// What is being done, or what the last act came to.
fn said(b: &mut Builder, form: &ModelsForm) {
    if let Some(doing) = form.asking {
        b.small("models-doing", doing, Tone::Plain);
    } else if let Some((words, tone)) = &form.note {
        b.small("models-note", words.clone(), *tone);
    }
}

fn blocks(b: &mut Builder, form: &ModelsForm) {
    let all = match &form.answer {
        Answer::Told(all) => all,
        Answer::NotThere => {
            b.quiet("models-not-there", w::NOT_THERE);
            return;
        }
        Answer::None => {
            said(b, form);
            if form.asking.is_none() {
                b.controls(
                    "models-again",
                    vec![act(id::REFRESH, w::REFRESH, Look::Outline, form)],
                );
            }
            return;
        }
    };
    match &form.doing {
        Doing::Nothing => {
            b.quiet("models-about", w::ABOUT);
            said(b, form);
            for job in Job::ALL {
                seat(b, form, all, job);
            }
            if let Some(memory) = &form.memory {
                remembered(b, form, memory);
            }
            providers(b, form, all);
            computer(b, &all.computer);
        }
        Doing::Choosing { job, from, find } => choosing(b, form, all, *job, from.as_ref(), find),
        Doing::Connecting { provider, .. } => connecting(b, form, provider),
    }
}

/// Labels and values.
fn facts(b: &mut Builder, id: &str, rows: Vec<(&str, String, Tone)>) {
    let rows = rows
        .into_iter()
        .map(|(label, value, tone)| vec![Cell::toned(label, Tone::Muted), Cell::toned(value, tone)])
        .collect();
    b.table(
        id,
        Table {
            columns: vec![column("", 160.0, false), column("", 240.0, true)],
            rows,
        },
    );
}

/// The AI of one job.
fn seat(b: &mut Builder, form: &ModelsForm, all: &AiModels, job: Job) {
    let code = job.code();
    let named = |what: &str| format!("{code}-{what}");
    section_heading(b, &named("heading"), job.name());
    b.quiet(&named("about"), job.about());
    let Some(seat) = job.seat(all) else {
        facts(
            b,
            &named("facts"),
            vec![(w::MODEL, w::BY_STUDIO.to_owned(), Tone::Plain)],
        );
        b.controls(
            &named("acts"),
            vec![act(
                &format!("{}{code}", id::CHOOSE),
                w::CHOOSE,
                Look::Outline,
                form,
            )],
        );
        return;
    };
    let ready = seat.state == "ready";
    let waits = seat.state == "warn_first";
    let at = engine_time(&seat.tested_at).map(en_in::date_time);
    facts(
        b,
        &named("facts"),
        vec![
            (w::MODEL, seat.model.clone(), Tone::Plain),
            (
                w::PROVIDER,
                provider_name(&seat.provider).to_owned(),
                Tone::Plain,
            ),
            (
                w::TESTED,
                w::answered_in(seat.millis, at.as_deref()),
                Tone::Plain,
            ),
            (
                w::STATE,
                if waits { w::WAITS } else { reason(&seat.state) }.to_owned(),
                if ready { Tone::Good } else { Tone::Warn },
            ),
        ],
    );
    let shown = form
        .provider(&seat.provider)
        .and_then(|one| one.warning.as_ref())
        .filter(|_| job == Job::Chooser);
    let mut acts = Vec::new();
    if let Some(shown) = shown {
        let words = format!(
            "{} {}",
            warning(&shown.code),
            w::rules_read(&day(&shown.read_on))
        );
        if waits {
            b.warning(&named("warning"), words).text(
                &named("means"),
                w::WARNING_MEANS,
                Tone::Plain,
            );
            acts.push(act(id::ACCEPT, w::ACCEPT, Look::Primary, form));
        } else {
            b.quiet(&named("warning"), words);
        }
        if ask::may_open(&shown.rules) {
            acts.push(act(id::RULES, w::OPEN_RULES, Look::Outline, form));
        }
    }
    acts.push(act(
        &format!("{}{code}", id::CHOOSE),
        w::CHANGE,
        Look::Outline,
        form,
    ));
    acts.push(act(
        &format!("{}{code}", id::USE_STUDIO),
        w::USE_STUDIO,
        Look::Ghost,
        form,
    ));
    b.controls(&named("acts"), acts);
}

/// A date of the engine's, as the desk writes one.
fn day(code: &str) -> String {
    engine_time(&format!("{code}T00:00:00+05:30"))
        .map_or_else(|| code.to_owned(), |at| en_in::date(at.date()))
}

/// What the AIs remember, each note with its button, and a box for another.
fn remembered(b: &mut Builder, form: &ModelsForm, memory: &AiMemory) {
    section_heading(b, "memory-heading", h::MEMORY);
    b.quiet("memory-about", h::MEMORY_ABOUT);
    if memory.notes.is_empty() {
        b.quiet("memory-none", h::MEMORY_NONE);
    } else {
        let rows = memory.notes.iter().map(|note| {
            let added = engine_time(&note.added).map(|at| en_in::date(at.date()));
            vec![
                Cell::plain(note.text.clone()),
                Cell::toned(added.unwrap_or_default(), Tone::Muted),
                if form.asking.is_some() {
                    Cell::plain("")
                } else {
                    Cell::press(h::MEMORY_FORGET, of(&format!("{}{}", id::FORGET, note.id)))
                },
            ]
        });
        let rows = rows.collect();
        b.table(
            "memory",
            Table {
                columns: vec![
                    column(h::MEMORY_NOTE, 320.0, true),
                    column(h::MEMORY_ADDED, 110.0, false),
                    column("", 90.0, false),
                ],
                rows,
            },
        );
    }
    b.field(
        &of_box(id::NOTE),
        Field {
            hint: h::MEMORY_BOX.to_owned(),
            value: Some(form.typed.clone()),
            submit: Some(of(id::KEEP)),
            reset: form.reset,
            width: Some(520.0),
            ..Field::default()
        },
    )
    .controls(
        "memory-add",
        vec![act(id::KEEP, h::MEMORY_ADD, Look::Outline, form)],
    );
}

fn providers(b: &mut Builder, form: &ModelsForm, all: &AiModels) {
    section_heading(b, "providers-heading", w::PROVIDERS);
    b.quiet("providers-about", w::PROVIDERS_ABOUT);
    let row = |one: &AiProvider| {
        let (state, tone) = if one.connected {
            (w::CONNECTED, Tone::Good)
        } else if one.code == STUDIO {
            ("", Tone::Muted)
        } else if one.open {
            (w::NOT_YET, Tone::Muted)
        } else {
            (w::CLOSED, Tone::Muted)
        };
        let press = if one.code == STUDIO {
            Cell::press(w::OPEN_STUDIO, of(id::OPEN_STUDIO))
        } else if one.connected {
            Cell::press(
                w::DISCONNECT,
                of(&format!("{}{}", id::DISCONNECT, one.code)),
            )
        } else if one.open {
            Cell::press(w::CONNECT, of(&format!("{}{}", id::CONNECT, one.code)))
        } else {
            Cell::plain("")
        };
        vec![
            Cell {
                text: provider_name(&one.code).to_owned(),
                note: one.address.clone(),
                ..Cell::default()
            },
            Cell::toned(state, tone),
            if form.asking.is_some() {
                Cell::plain("")
            } else {
                press
            },
        ]
    };
    b.table(
        "providers",
        Table {
            columns: vec![
                column("", 240.0, true),
                column("", 120.0, false),
                column("", 150.0, false),
            ],
            rows: all.providers.iter().map(row).collect(),
        },
    );
}

fn computer(b: &mut Builder, here: &AiComputer) {
    section_heading(b, "computer-heading", w::COMPUTER);
    let size = |bytes: Option<u64>| bytes.map_or_else(|| desk::NO_VALUE.to_owned(), w::gb);
    let card = match (&here.card, here.card_memory) {
        (Some(card), Some(memory)) => format!("{card}, {}", w::gb(memory)),
        (Some(card), None) => card.clone(),
        (None, _) if here.shared => w::SHARED.to_owned(),
        (None, _) => w::NO_CARD.to_owned(),
    };
    let processor = match here.cores {
        Some(cores) => w::cores(&here.processor, cores),
        None => here.processor.clone(),
    };
    facts(
        b,
        "computer",
        vec![
            (w::PROCESSOR, processor, Tone::Plain),
            (w::MEMORY, size(here.memory), Tone::Plain),
            (w::CARD, card, Tone::Plain),
            (w::DISK, size(here.disk_free), Tone::Plain),
        ],
    );
    if here.weak {
        b.warning("computer-weak", w::WEAK);
    }
    let figure = |title: &str| {
        let mut one = column(title, 150.0, false);
        one.numbers = true;
        one
    };
    b.table(
        "computer-sizes",
        Table {
            columns: vec![
                figure(w::SIZE),
                figure(w::NEEDS),
                column(w::RUNS, 120.0, true),
            ],
            rows: here
                .sizes
                .iter()
                .map(|one| {
                    vec![
                        Cell::plain(one.size.clone()),
                        Cell::plain(w::gb(one.needs)),
                        fits(one.fit.as_deref()),
                    ]
                })
                .collect(),
        },
    )
    .quiet("computer-detail", w::SIZES_DETAIL);
}

fn fits(code: Option<&str>) -> Cell {
    let tone = match code {
        Some("well") => Tone::Good,
        Some("slowly") => Tone::Warn,
        _ => Tone::Muted,
    };
    Cell::toned(w::fit(code), tone)
}

/// Choosing the model of a job: where it runs, then which.
fn choosing(
    b: &mut Builder,
    form: &ModelsForm,
    all: &AiModels,
    job: Job,
    from: Option<&(String, Option<AiModelList>)>,
    find: &str,
) {
    section_heading(b, "choosing-heading", &w::choosing(job.name()));
    b.quiet(
        "choosing-about",
        match job {
            Job::Chooser => w::CHOOSER_SENT,
            Job::Reader => w::READER_ABOUT,
            Job::Helper => w::HELPER_ABOUT,
        },
    )
    .text("choosing-whose", w::WHOSE, Tone::Plain)
    .controls(
        "choosing-from",
        all.providers
            .iter()
            .filter(|one| job.takes(one))
            .map(|one| {
                let picked = from.is_some_and(|(code, _)| *code == one.code);
                act(
                    &format!("{}{}", id::FROM, one.code),
                    provider_name(&one.code),
                    if picked { Look::Primary } else { Look::Outline },
                    form,
                )
            })
            .collect(),
    );
    if from.is_none() {
        b.quiet("choosing-connect", w::WHOSE_DETAIL);
    }
    said(b, form);
    if let Some((code, Some(list))) = from {
        let shown = form
            .provider(code)
            .and_then(|one| one.warning.as_ref())
            .filter(|_| job == Job::Chooser);
        if let Some(shown) = shown {
            b.quiet("choosing-warning", warning(&shown.code));
        }
        let own = form.provider(code).is_some_and(|one| one.own);
        models(b, form, list, find, own);
    }
    b.controls(
        "choosing-cancel",
        vec![act(id::CANCEL, w::CANCEL, Look::Ghost, form)],
    );
}

fn models(b: &mut Builder, form: &ModelsForm, list: &AiModelList, find: &str, own: bool) {
    if let Some(left) = list.remaining_usd {
        b.quiet("choosing-left", w::remaining(left));
    }
    b.field(
        &of_box(id::FIND),
        Field {
            label: Some(w::FIND.to_owned()),
            value: Some(find.to_owned()),
            reset: form.reset,
            width: Some(420.0),
            ..Field::default()
        },
    );
    let (found, count) = ask::found(&list.models, find);
    let here = found.iter().any(|one| one.fit.is_some());
    let exact = found.iter().any(|one| one.id == find.trim());
    if count == 0 && find.trim().is_empty() {
        b.quiet("choosing-none", w::NO_MODELS);
    }
    if !found.is_empty() {
        let mut columns = vec![column(w::MODEL, 260.0, true)];
        if here {
            columns.push(column(w::ON_THIS_COMPUTER, 130.0, false));
        }
        columns.push(column("", 110.0, false));
        let rows = found
            .iter()
            .map(|one| {
                let mut row = vec![Cell::plain(one.id.clone())];
                if here {
                    row.push(fits(one.fit.as_deref()));
                }
                row.push(if form.asking.is_some() {
                    Cell::plain("")
                } else {
                    Cell::press(w::TEST, of(&format!("{}{}", id::MODEL, one.id)))
                });
                row
            })
            .collect();
        b.table("choosing-models", Table { columns, rows });
    }
    if count > MOST_SHOWN {
        b.quiet("choosing-more", w::shown_of(MOST_SHOWN, count));
    }
    if !find.trim().is_empty() && !exact {
        b.controls(
            "choosing-typed",
            vec![act(id::TYPED, w::TEST_TYPED, Look::Outline, form)],
        );
    }
    b.quiet(
        "choosing-detail",
        if own {
            w::TEST_DETAIL
        } else {
            w::TEST_DETAIL_CLOUD
        },
    );
}

fn connecting(b: &mut Builder, form: &ModelsForm, code: &str) {
    let Some(one) = form.provider(code) else {
        return;
    };
    section_heading(
        b,
        "connecting-heading",
        &w::connecting(provider_name(&one.code)),
    );
    if one.has_address {
        b.field(
            &of_box(id::ADDRESS),
            Field {
                label: Some(w::ADDRESS.to_owned()),
                hint: if one.own {
                    w::ADDRESS_OWN
                } else {
                    w::ADDRESS_CLOUD
                }
                .to_owned(),
                submit: Some(of(id::SEND)),
                reset: form.reset,
                width: Some(420.0),
                ..Field::default()
            },
        )
        .quiet(
            "connecting-address",
            if one.own {
                w::OWN_DETAIL
            } else {
                w::OTHER_DETAIL
            },
        );
    }
    b.field(
        &of_box(id::KEY),
        Field {
            label: Some(if one.needs_key { w::KEY } else { w::KEY_IF_ANY }.to_owned()),
            masked: true,
            submit: Some(of(id::SEND)),
            reset: form.reset,
            width: Some(420.0),
            ..Field::default()
        },
    );
    if one.needs_key {
        b.quiet("connecting-key", w::KEY_DETAIL);
    }
    b.controls(
        "connecting-acts",
        vec![
            act(id::SEND, w::CONNECT, Look::Primary, form),
            act(id::CANCEL, w::CANCEL, Look::Ghost, form),
        ],
    );
    said(b, form);
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::{Page, Part as Block};
    use flinttrade_view::helper::AiNote;

    const ALL: &str = r#"{"providers":[
        {"code":"local","open":true,"own":true,"has_address":false,"needs_key":false,"address":null,"connected":false,"has_key":false,"warning":null},
        {"code":"own_server","open":true,"own":true,"has_address":true,"needs_key":false,"address":"http://127.0.0.1:11434/v1","connected":true,"has_key":false,"warning":null},
        {"code":"open_ai","open":true,"own":false,"has_address":false,"needs_key":true,"address":null,"connected":true,"has_key":true,
         "warning":{"code":"asks_for_human_review","rules":"https://example.com/rules","read_on":"2026-12-30"}},
        {"code":"gemini","open":true,"own":false,"has_address":false,"needs_key":true,"address":null,"connected":false,"has_key":false,"warning":null},
        {"code":"copilot","open":false,"own":false,"has_address":false,"needs_key":true,"address":null,"connected":false,"has_key":false,"warning":null}],
        "chooser":{"provider":"open_ai","model":"model-1","state":"warn_first","version":"ab","answers_as":"model-1","millis":2310,"tokens":80,"tested_at":"2027-01-01T18:00:00+05:30"},
        "reader":null,
        "computer":{"processor":"A processor","cores":8,"memory":17179869184,"disk_free":107374182400,"card":null,"card_memory":null,"shared":false,
         "sizes":[{"size":"4B","needs":4294967296,"fit":"slowly"}],"weak":true}}"#;

    fn told() -> ModelsForm {
        let mut form = ModelsForm::new();
        let all = serde_json::from_str(ALL).expect("read");
        form.take(None, Local::Told(Told::All(all)));
        form
    }

    fn page(form: &ModelsForm) -> Page {
        let mut b = Builder::window();
        blocks(&mut b, form);
        b.finish()
    }

    fn has(page: &Page, id: &str) -> bool {
        page.blocks.iter().any(|b| b.id == id)
    }

    /// Everything that takes a press.
    fn presses(page: &Page) -> Vec<String> {
        let ids = page.blocks.iter().flat_map(|b| match &b.part {
            Block::Controls { controls } => controls
                .iter()
                .filter_map(|c| match c {
                    Control::Button {
                        id,
                        disabled: false,
                        ..
                    } => Some(id.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            Block::Table { table } => table
                .rows
                .iter()
                .flatten()
                .filter_map(|cell| cell.press.clone())
                .collect(),
            _ => Vec::new(),
        });
        ids.filter_map(|id| id.strip_prefix(press::MODELS).map(str::to_owned))
            .collect()
    }

    #[::core::prelude::v1::test]
    fn a_cloud_ai_waits_for_its_warning_and_then_shows_it_quietly() {
        let mut form = told();
        let shown = page(&form);
        assert!(has(&shown, "chooser-means"));
        let open = presses(&shown);
        assert!(open.contains(&id::ACCEPT.to_owned()) && open.contains(&id::RULES.to_owned()));
        if let Answer::Told(all) = &mut form.answer {
            all.chooser.as_mut().expect("seat").state = "ready".to_owned();
        }
        let shown = page(&form);
        assert!(has(&shown, "chooser-warning") && !has(&shown, "chooser-means"));
        assert!(!presses(&shown).contains(&id::ACCEPT.to_owned()));
    }

    #[::core::prelude::v1::test]
    fn each_provider_offers_only_what_it_can_do() {
        let open = presses(&page(&told()));
        for id in [
            "connect:gemini",
            "disconnect:open_ai",
            "disconnect:own_server",
            "open-studio",
        ] {
            assert!(open.iter().any(|one| one == id), "{id}");
        }
        assert!(!open.iter().any(|one| one.contains("copilot")));
    }

    #[::core::prelude::v1::test]
    fn the_news_stays_on_the_users_own_models() {
        let mut form = told();
        let pick = |form: &mut ModelsForm, job| {
            form.doing = Doing::Choosing {
                job,
                from: None,
                find: String::new(),
            };
            presses(&page(form))
        };
        let chooser = pick(&mut form, Job::Chooser);
        assert!(chooser.contains(&"from:open_ai".to_owned()));
        assert!(!chooser.contains(&"from:gemini".to_owned()));
        let reader = pick(&mut form, Job::Reader);
        assert!(reader.contains(&"from:local".to_owned()));
        assert!(reader.contains(&"from:own_server".to_owned()));
        assert!(!reader.contains(&"from:open_ai".to_owned()));
    }

    #[::core::prelude::v1::test]
    fn each_note_can_be_forgotten_and_another_added() {
        let mut form = told();
        assert!(!has(&page(&form), "memory-heading"), "not read yet");
        let note = AiNote {
            id: 7,
            text: "One trade a day.".to_owned(),
            ..AiNote::default()
        };
        let memory = AiMemory { notes: vec![note] };
        form.typed = "half written".to_owned();
        let forgot = Local::Told(Told::Memory(memory.clone()));
        form.take(Some(h::MEMORY_GONE), forgot);
        assert_eq!(form.typed, "half written");
        let ids = presses(&page(&form));
        assert!(ids.iter().any(|id| id == "forget:7") && ids.iter().any(|id| id == id::KEEP));
        form.take(Some(h::MEMORY_KEPT), Local::Told(Told::Memory(memory)));
        assert!(form.typed.is_empty());
        form.take(
            Some(h::MEMORY_GONE),
            Local::Told(Told::Memory(AiMemory::default())),
        );
        assert!(has(&page(&form), "memory-none"));
    }

    #[::core::prelude::v1::test]
    fn a_company_may_help_but_needs_no_warning_for_it() {
        let form = told();
        let all = form.all().expect("all");
        let open = &all.providers[2];
        assert!(Job::Helper.takes(open) && !Job::Reader.takes(open));
        assert!(!Job::Helper.takes(&all.providers[3]), "not connected");
        assert!(has(&page(&form), "helper-heading") && !has(&page(&form), "helper-warning"));
    }

    #[::core::prelude::v1::test]
    fn a_model_is_picked_from_the_list_or_typed() {
        let mut form = told();
        form.doing = Doing::Choosing {
            job: Job::Chooser,
            from: Some(("own_server".to_owned(), None)),
            find: String::new(),
        };
        let list = r#"{"models":[{"id":"small:4b","fit":"slowly"},{"id":"big:70b","fit":"not"}],"remaining_usd":null}"#;
        let list = serde_json::from_str(list).expect("list");
        form.take(None, Local::Told(Told::List(list)));
        let open = presses(&page(&form));
        assert!(open.contains(&"model:small:4b".to_owned()));
        assert!(!open.contains(&id::TYPED.to_owned()));
        if let Doing::Choosing { find, .. } = &mut form.doing {
            "other:8b".clone_into(find);
        }
        assert!(presses(&page(&form)).contains(&id::TYPED.to_owned()));
        // A refusal keeps the list and says why.
        form.take(
            Some(w::CHOSEN),
            Local::Refused {
                code: None,
                why: "small:4b was not chosen".to_owned(),
            },
        );
        assert!(has(&page(&form), "models-note") && matches!(form.doing, Doing::Choosing { .. }));
    }

    #[::core::prelude::v1::test]
    fn a_typed_key_is_never_on_the_page_and_goes_once_connected() {
        let mut form = told();
        let mut key = SecretEntry::new(Kind::Key);
        key.fill("sk-a-typed-key");
        form.doing = Doing::Connecting {
            provider: "gemini".to_owned(),
            address: String::new(),
            key,
        };
        let shown = page(&form);
        assert!(presses(&shown).contains(&id::SEND.to_owned()));
        let json = serde_json::to_string(&shown).expect("json");
        assert!(!json.contains("sk-a-typed-key"));
        let all = serde_json::from_str(ALL).expect("read");
        form.take(Some(w::NOW_CONNECTED), Local::Told(Told::All(all)));
        assert!(matches!(form.doing, Doing::Nothing));
    }
}
