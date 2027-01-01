//! The Morning brief widget: what an AI model on the person's own computer
//! makes of the day's planned events and the news of a watchlist's shares.
//!
//! The person picks a watchlist and the engine gathers the events and news.
//! What would be sent is then shown, and only a press on Send hands it to
//! the Unsloth Studio the desk is connected to ([`crate::ask_model`]), or to
//! the AI chosen for the news in Settings, AI models, which the engine asks.
//! That one too runs at the person's own place. The engine checks the answer and keeps it for the day. No cloud AI is
//! offered: the news is Upstox's, whose terms don't say it may go to one.
//!
//! Nothing acts on a brief: no order, strategy or limit reads it here.

use std::time::{Duration, Instant};

use flinttrade_desk_core::ai_models::{self, Told};
use flinttrade_desk_core::draft_view::{self, Fault};
use flinttrade_desk_core::upkeep::sentence;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    page::{Look, Page, Part, StoryEntry},
};
use flinttrade_view::ai_models::{AiSeat, provider_name, reason};
use flinttrade_view::assistant::{Problem, Reach};
use flinttrade_view::brief::{BriefQuestion, BriefSource, KeptBrief, Risk, SHARES, lacks, refused};
use flinttrade_view::words::{brief as w, desk, strategies as studio};
use flinttrade_view::{en_in, theme::LinkColour};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    ask_model::{self, Stopper},
    engine::{
        EngineLink,
        client::{LinkError, Local, Tested},
        now_ist,
    },
    instrument::Instrument,
    page::{Builder, button, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    settings_panel::Section,
    share::Listed,
    shortcuts::OpenStudio,
    studio::{StudioRunner, chat::Conversation},
    watchlist::Watchlists,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Brief";

/// How long a read of today's brief stands: another desk may write one, and
/// the day turns.
const STANDS: Duration = Duration::from_mins(5);
/// How often the widget looks whether it is time to read.
const BEAT: Duration = Duration::from_secs(30);

mod press {
    pub const LIST: &str = "list-";
    pub const GATHER: &str = "gather";
    pub const BACK: &str = "back";
    pub const FULL: &str = "full";
    pub const MODEL: &str = "model-";
    pub const SEND: &str = "send";
    pub const STOP: &str = "stop";
    pub const STUDIO: &str = "studio";
    pub const MODELS: &str = "models";
    pub const SOURCE: &str = "source-";
}

/// The shares a brief would be about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    /// The watchlist.
    pub list: u32,
    /// Its name.
    pub name: String,
    /// Its NSE shares, at most [`SHARES`].
    pub shares: Vec<String>,
    /// How many it has in all.
    pub of: usize,
}

/// Where writing a new one stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step {
    /// The shares are being chosen.
    #[default]
    Choose,
    /// The engine gathers the events and news.
    Gathering,
    /// This is what would be sent.
    Ready(Box<BriefQuestion>),
    /// This model is writing.
    Writing(String),
    /// The engine checks what it wrote.
    Checking,
}

/// What is known of today's brief.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Today {
    /// It is being read.
    #[default]
    Reading,
    /// Today's, or that there is none.
    Read(Option<Box<KeptBrief>>),
    /// This session or engine has none.
    Never,
    /// It could not be read now.
    Later,
}

/// The morning brief panel.
pub struct BriefPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    conversation: Entity<Conversation>,
    runner: Entity<StudioRunner>,
    /// The watchlist chosen; saved with the layout.
    list: Option<u32>,
    today: Today,
    step: Step,
    /// Why the last try failed.
    fault: Option<String>,
    /// The full text is open.
    full: bool,
    /// The model the person picked.
    model: Option<String>,
    /// The AI chosen for the news, as the engine last told.
    reader: Option<AiSeat>,
    stop: Option<Stopper>,
    /// The engine session all this was read in.
    generation: Option<u64>,
    asked: Option<Instant>,
    on_show: OnShow,
    reading: Option<Task<()>>,
    work: Option<Task<()>>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl Drop for BriefPanel {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The NSE shares of watchlist `id`, or of the first with symbols of its
/// own. A share's future or option stands for the share.
fn picked(lists: &Watchlists, id: Option<u32>) -> Picked {
    let own = || lists.lists.iter().filter(|list| list.scan.is_none());
    let Some(list) = own()
        .find(|list| Some(list.id) == id)
        .or_else(|| own().next())
    else {
        return Picked::default();
    };
    let mut shares: Vec<String> = Vec::new();
    for item in &list.items {
        let share = match item {
            Instrument::Share(share) => Some(*share),
            written => written.underlying().and_then(|on| on.share()),
        };
        if let Some(share) = share.filter(|share| share.exchange == Listed::Nse) {
            let code = share.symbol.as_str().to_owned();
            if !shares.contains(&code) {
                shares.push(code);
            }
        }
    }
    let of = shares.len();
    shares.truncate(SHARES);
    Picked {
        list: list.id,
        name: list.name.clone(),
        shares,
        of,
    }
}

impl BriefPanel {
    /// A brief widget restored from `saved`, or a new one.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let conversation = h.assistant.clone();
        let runner = conversation.read(cx).runner().clone();
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.read(cx);
                        cx.notify();
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        Self {
            h: h.clone(),
            list: saved
                .and_then(|saved| saved.get("list")?.as_u64())
                .and_then(|id| u32::try_from(id).ok()),
            today: Today::Reading,
            step: Step::Choose,
            fault: None,
            full: false,
            model: None,
            reader: None,
            stop: None,
            generation: None,
            asked: None,
            on_show: OnShow::default(),
            reading: None,
            work: None,
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.watch, |_, _, cx| cx.notify()),
                cx.observe(&runner, |_, _, cx| cx.notify()),
                cx.observe(&conversation, |_, _, cx| cx.notify()),
                cx.observe(&engine, |this, _, cx| {
                    this.follow(cx);
                    cx.notify();
                }),
            ],
            engine,
            conversation,
            runner,
        }
    }

    fn stop(&self) {
        if let Some(stop) = &self.stop {
            stop.stop();
        }
    }

    /// Forgets what another session of the engine told.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now == self.generation {
            return;
        }
        self.stop();
        self.generation = now;
        self.today = Today::Reading;
        self.step = Step::Choose;
        self.fault = None;
        self.stop = None;
        self.asked = None;
        self.reading = None;
        self.work = None;
    }

    /// Reads today's brief when it is time to.
    fn read(&mut self, cx: &mut Context<'_, Self>) {
        self.follow(cx);
        if self.reading.is_some() || self.asked.is_some_and(|at| at.elapsed() < STANDS) {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        self.asked = Some(Instant::now());
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.brief(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.today = match result {
                    Ok(Tested::Told(kept)) => Today::Read(kept.map(Box::new)),
                    Ok(Tested::NotThere) => Today::Never,
                    Ok(Tested::Refused(_)) => Today::Later,
                    Err(error) => {
                        this.failed(generation, &error, cx);
                        Today::Later
                    }
                };
                cx.notify();
            });
        }));
    }

    fn failed(&self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>) {
        self.engine
            .update(cx, |link, cx| link.read_failed(generation, error, cx));
    }

    /// Has the engine gather the events and news. No model is asked.
    fn gather(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        if self.step != Step::Choose {
            return;
        }
        let shares = picked(&self.h.watch.read(cx).lists, self.list).shares;
        self.step = Step::Gathering;
        self.fault = None;
        self.full = false;
        self.conversation
            .update(cx, |conversation, cx| conversation.refresh(cx));
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let chosen = ai_models::ask(&reader.client, &reader.session, None);
            let question = reader.client.brief_question(&reader.session, &shares);
            (chosen, question)
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let (chosen, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reader = match chosen {
                    Ok(Local::Told(Told::All(all))) => all.reader,
                    _ => None,
                };
                match result {
                    Ok(Tested::Told(question)) => this.step = Step::Ready(Box::new(question)),
                    other => this.not_told(generation, &other, cx),
                }
                cx.notify();
            });
        }));
    }

    /// The engine gave nothing: back to the choice, saying why.
    fn not_told<T>(
        &mut self,
        generation: u64,
        result: &Result<Tested<T>, LinkError>,
        cx: &mut Context<'_, Self>,
    ) {
        self.step = Step::Choose;
        self.fault = Some(match result {
            Ok(Tested::Refused(why)) => refused(&why.error, why.message.as_deref()),
            Ok(Tested::NotThere) => w::NEVER.to_owned(),
            _ => w::LATER.to_owned(),
        });
        if let Err(error) = result {
            self.failed(generation, error, cx);
        }
    }

    /// Sends what is shown to the model, once for one press.
    fn send(&mut self, cx: &mut Context<'_, Self>) {
        let Step::Ready(question) = &self.step else {
            return;
        };
        if let Some(seat) = &self.reader {
            let (model, question) = (seat.model.clone(), question.clone());
            self.send_to_reader(model, question, cx);
            return;
        }
        let Some(model) = ask_model::model(self.conversation.read(cx), self.model.as_ref()) else {
            return;
        };
        let request = draft_view::brief_request(question, &model);
        let address = self.runner.read(cx).address().base_url();
        let question = question.clone();
        match ask_model::start(self.runner.read(cx), &request, &address) {
            Err(problem) => self.fault = Some(problem.sentence()),
            Ok(answer) => {
                self.fault = None;
                self.stop = Some(answer.stopper());
                self.step = Step::Writing(model.clone());
                self.work = Some(cx.spawn(async move |this, cx| {
                    let answer = answer.wait(cx.background_executor()).await;
                    let _ = this.update(cx, |this, cx| {
                        this.answered(question, &model, answer, cx);
                        cx.notify();
                    });
                }));
            }
        }
    }

    /// The same to the AI chosen for the news, which the engine asks.
    fn send_to_reader(
        &mut self,
        model: String,
        question: Box<BriefQuestion>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        self.fault = None;
        self.step = Step::Writing(model);
        let asked = question.clone();
        let job = cx
            .background_executor()
            .spawn(async move { ai_models::read_news(&reader.client, &reader.session, &asked) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Local::Told(answer)) => {
                        this.answered(question, &answer.model, Ok(answer.text), cx);
                    }
                    other => {
                        this.fault = Some(match other {
                            Ok(Local::Refused { why, .. }) => sentence(&why),
                            _ => w::LATER.to_owned(),
                        });
                        this.step = Step::Ready(question);
                    }
                }
                cx.notify();
            });
        }));
    }

    /// The model is done: the engine checks and keeps what it wrote.
    fn answered(
        &mut self,
        question: Box<BriefQuestion>,
        model: &str,
        answer: Result<String, Fault>,
        cx: &mut Context<'_, Self>,
    ) {
        self.stop = None;
        let text = match answer {
            Ok(text) => text,
            Err(fault) => {
                if fault == Fault::Studio(Problem::KeyRefused) {
                    self.runner.update(cx, |runner, cx| runner.key_refused(cx));
                }
                self.fault = Some(worded(&fault));
                self.step = Step::Ready(question);
                return;
            }
        };
        let Some(reader) = self.engine.read(cx).reader() else {
            self.step = Step::Choose;
            return;
        };
        self.step = Step::Checking;
        let generation = reader.generation;
        let model = model.to_owned();
        let job = cx.background_executor().spawn(async move {
            reader
                .client
                .brief_answer(&reader.session, &question.question, &model, &text)
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Tested::Told(kept)) => {
                        this.today = Today::Read(Some(Box::new(kept)));
                        this.asked = Some(Instant::now());
                        this.reading = None;
                        this.step = Step::Choose;
                    }
                    other => this.not_told(generation, &other, cx),
                }
                cx.notify();
            });
        }));
    }

    fn pressed(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if let Some(list) = id.strip_prefix(press::LIST) {
            if self.step == Step::Choose {
                self.list = list.parse().ok();
                self.fault = None;
                self.h.save.update(cx, |_, cx| cx.notify());
            }
        } else if let Some(model) = id.strip_prefix(press::MODEL) {
            self.model = Some(model.to_owned());
        } else if let Some(source) = id.strip_prefix(press::SOURCE) {
            let page = self.sources().and_then(|all| all.get(source)?.page());
            if let Some(page) = page {
                cx.open_url(page);
            }
        } else {
            match id {
                press::GATHER => self.gather(cx),
                press::BACK if matches!(self.step, Step::Ready(_)) => {
                    self.step = Step::Choose;
                    self.fault = None;
                }
                press::FULL => self.full = !self.full,
                press::SEND => self.send(cx),
                press::STOP => self.stop(),
                press::MODELS => {
                    Desk::global(cx).update(cx, |d, cx| d.open_settings_at(Section::Models, cx));
                }
                press::STUDIO => cx.dispatch_action(&OpenStudio),
                _ => {}
            }
        }
    }

    /// The events and news on screen.
    fn sources(&self) -> Option<&Sources> {
        match (&self.step, &self.today) {
            (Step::Ready(question), _) => Some(&question.sources),
            (_, Today::Read(Some(kept))) => Some(&kept.sources),
            _ => None,
        }
    }
}

type Sources = std::collections::BTreeMap<String, BriefSource>;

/// Why the model gave no answer, in words for a brief.
fn worded(fault: &Fault) -> String {
    match fault {
        Fault::Cut => w::CUT.to_owned(),
        Fault::Stopped | Fault::Studio(_) => fault.sentence(),
    }
}

/// What the page is drawn from.
struct View<'a> {
    signed_in: bool,
    today: &'a Today,
    step: &'a Step,
    fault: Option<&'a str>,
    full: bool,
    lists: &'a Watchlists,
    picked: Picked,
    reach: Reach,
    address: String,
    models: Vec<String>,
    model: Option<String>,
    reader: Option<&'a AiSeat>,
    /// The model at work can be stopped.
    stoppable: bool,
}

impl View<'_> {
    fn page(&self) -> Page {
        let mut b = Builder::widget();
        if !self.signed_in {
            b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
            return b.finish();
        }
        match self.today {
            Today::Never => {
                b.empty("nothing", w::NONE_YET, w::NEVER);
                return b.finish();
            }
            Today::Later => {
                b.warning("today", w::LATER);
            }
            Today::Reading | Today::Read(_) => {}
        }
        match self.step {
            Step::Choose => {
                match self.today {
                    Today::Read(Some(kept)) => {
                        shown(&mut b, kept);
                        b.rule("then").heading("new", w::NEW, None);
                    }
                    Today::Read(None) => {
                        b.heading("none", w::NONE_YET, None)
                            .quiet("none-detail", w::NONE_YET_DETAIL);
                    }
                    _ => {}
                }
                self.choice(&mut b);
            }
            Step::Gathering => {
                b.empty("wait", w::GATHERING, w::GATHERING_DETAIL);
            }
            Step::Ready(question) => self.sent(&mut b, question),
            Step::Writing(model) => {
                b.heading("writing", &w::writing(model), None)
                    .quiet("wait", studio::DRAFT_WAIT);
                if self.stoppable {
                    b.controls(
                        "stop",
                        vec![button(
                            press::STOP,
                            studio::DRAFT_STOP,
                            Look::Outline,
                            false,
                        )],
                    );
                }
            }
            Step::Checking => {
                b.text("wait", w::CHECKING, Tone::Muted);
            }
        }
        b.finish()
    }

    /// The watchlist to read about.
    fn choice(&self, b: &mut Builder) {
        b.small("shares", w::SHARES_OF, Tone::Muted);
        let own = self.lists.lists.iter().filter(|list| list.scan.is_none());
        b.controls(
            "lists",
            own.map(|list| {
                tab(
                    &format!("{}{}", press::LIST, list.id),
                    &list.name,
                    list.id == self.picked.list,
                )
            })
            .collect(),
        );
        let Picked {
            name, shares, of, ..
        } = &self.picked;
        b.quiet(
            "count",
            if shares.is_empty() {
                w::NO_SHARES.to_owned()
            } else if *of > shares.len() {
                w::first_of(SHARES, *of, name)
            } else {
                w::shares_of(*of, name)
            },
        );
        self.why(b);
        b.controls(
            "gather",
            vec![button(press::GATHER, w::GATHER, Look::Primary, false)],
        );
    }

    fn why(&self, b: &mut Builder) {
        if let Some(fault) = self.fault {
            b.warning("fault", fault);
        }
    }

    /// What would be sent, where to, and the button that sends it.
    fn sent(&self, b: &mut Builder, question: &BriefQuestion) {
        b.place("sent").heading("sent", w::SENT, None);
        from(b, &question.sources, &question.missing);
        b.controls(
            "full",
            vec![
                tab(press::FULL, w::FULL_TEXT, self.full),
                button(press::BACK, w::BACK, Look::Ghost, false),
            ],
        );
        if self.full {
            b.text("told", &question.system, Tone::Plain).add(
                "given",
                Part::Text {
                    text: question.given(),
                    tone: Tone::Muted,
                    small: true,
                    mono: true,
                },
            );
        }
        self.why(b);
        if let Some(seat) = self.reader {
            to_reader(b, seat);
            return;
        }
        let problem = match (self.reach, &self.model) {
            (Reach::Ready, Some(model)) => {
                if self.models.len() > 1 {
                    let models = self.models.iter();
                    b.small("models-title", studio::DRAFT_MODEL, Tone::Muted)
                        .controls(
                            "models",
                            models
                                .map(|id| tab(&format!("{}{id}", press::MODEL), id, id == model))
                                .collect(),
                        );
                }
                b.quiet("where", w::sent_to(&self.address)).controls(
                    "send",
                    vec![button(
                        press::SEND,
                        &studio::draft_send(model),
                        Look::Primary,
                        false,
                    )],
                );
                return;
            }
            (Reach::Ready, None) => Problem::NoModel,
            _ => Problem::NotConnected,
        };
        b.small("missing-model", problem.sentence(), Tone::Warn)
            .controls(
                "studio",
                vec![button(
                    press::STUDIO,
                    studio::DRAFT_OPEN_STUDIO,
                    Look::Primary,
                    false,
                )],
            );
    }
}

/// Where it goes when the person chose an AI for the news.
fn to_reader(b: &mut Builder, seat: &AiSeat) {
    let change = button(press::MODELS, w::OPEN_MODELS, Look::Outline, false);
    if seat.state == "ready" {
        b.quiet(
            "where",
            w::sent_to_reader(&seat.model, provider_name(&seat.provider)),
        )
        .controls(
            "send",
            vec![
                button(
                    press::SEND,
                    &studio::draft_send(&seat.model),
                    Look::Primary,
                    false,
                ),
                change,
            ],
        );
    } else {
        b.small("missing-model", reason(&seat.state), Tone::Warn)
            .controls("reader", vec![change]);
    }
}

/// Today's brief.
fn shown(b: &mut Builder, kept: &KeptBrief) {
    let brief = &kept.brief;
    let tone = match brief.risk {
        Risk::Usual => Tone::Plain,
        Risk::Raised => Tone::Warn,
        Risk::High => Tone::Down,
    };
    b.figure("risk", brief.risk.words(), w::RISK_DETAIL, tone)
        .text("summary", &brief.summary, Tone::Plain)
        .quiet(
            "written",
            w::written(brief.model(), &en_in::date_time(brief.known_at)),
        )
        .quiet("note", w::NOTE)
        .heading("pauses", w::PAUSES, None);
    if brief.pauses.is_empty() {
        b.quiet("no-pauses", w::NO_PAUSES);
    } else {
        let pauses = brief.pauses.iter().map(|pause| StoryEntry {
            time: pause.when(),
            what: pause.about(),
            why: pause.reason.clone(),
            tone: Tone::Warn,
            ..StoryEntry::default()
        });
        b.story("pause-list", pauses.collect());
    }
    if !brief.playbooks.is_empty() {
        b.heading("playbooks", w::PLAYBOOKS, None).text(
            "left-on",
            brief.playbooks.join(w::JOIN),
            Tone::Plain,
        );
    }
    b.heading("from", w::SOURCES, None);
    from(b, &kept.sources, &kept.missing);
}

/// The events and news, and what could not be found out.
fn from(b: &mut Builder, sources: &Sources, missing: &[String]) {
    if sources.is_empty() {
        b.quiet("no-sources", w::NO_SOURCES);
    } else {
        // `n2` before `n10`.
        let mut sources: Vec<(&String, &BriefSource)> = sources.iter().collect();
        sources.sort_by_key(|(id, _)| (id.chars().next(), id.len(), *id));
        let entries = sources.into_iter().map(|(id, source)| StoryEntry {
            what: source.title.clone(),
            why: source.about(),
            press: source.page().map(|_| format!("{}{id}", press::SOURCE)),
            ..StoryEntry::default()
        });
        b.story("sources", entries.collect());
    }
    for (n, lack) in lacks(missing).into_iter().enumerate() {
        b.small(&format!("lack-{n}"), lack, Tone::Muted);
    }
}

impl ScreenPanel for BriefPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let (watch, runner) = (self.h.watch.read(cx), self.runner.read(cx));
        let conversation = self.conversation.read(cx);
        let view = View {
            signed_in: self.engine.read(cx).reader().is_some(),
            today: match &self.today {
                // Yesterday's is not today's.
                Today::Read(Some(kept)) if !of_today(kept) => &Today::Read(None),
                today => today,
            },
            step: &self.step,
            fault: self.fault.as_deref(),
            full: self.full,
            picked: picked(&watch.lists, self.list),
            lists: &watch.lists,
            reach: runner.reach(),
            address: runner.address().base_url(),
            models: ask_model::models(conversation),
            model: ask_model::model(conversation, self.model.as_ref()),
            reader: self.reader.as_ref(),
            stoppable: self.stop.is_some(),
        };
        Screen::Page(Box::new(view.page()))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = action {
            self.pressed(&id, cx);
            cx.notify();
        }
    }
}

fn of_today(kept: &KeptBrief) -> bool {
    kept.brief.day == now_ist().date().to_string()
}

impl EventEmitter<PanelEvent> for BriefPanel {}
impl Focusable for BriefPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for BriefPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = serde_json::json!({ "list": self.list });
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for BriefPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_BRIEF,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_BRIEF.into())
    }
}

impl Render for BriefPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // The first time it shows, and when it comes back after a while.
        self.on_show.drawn();
        self.read(cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_BRIEF,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::Share;
    use flinttrade_screens::tracking::page::Control;
    use serde_json::json;

    fn question() -> BriefQuestion {
        serde_json::from_value(json!({
            "question": "q", "day": "2026-12-30", "name": "day_brief", "system": "Read it.",
            "user": "{\"news\":[]}", "schema": {},
            "sources": {
                "e1": {"title": "ITC board meeting", "symbols": ["ITC"], "link": null},
                "n1": {"title": "Cigarette duty", "symbols": ["ITC"], "link": "https://example.com/a"}
            },
            "missing": ["economic_calendar", "news_sign_in"]
        }))
        .expect("question")
    }

    fn kept(pauses: Value) -> KeptBrief {
        let asked = question();
        KeptBrief {
            brief: serde_json::from_value(json!({
                "version": "qwen, question 0123456789ab", "day": "2026-12-30",
                "known_at": "2026-12-30T08:50:00+05:30", "risk": "high",
                "summary": "Results today.", "pauses": pauses, "playbooks": []
            }))
            .expect("brief"),
            sources: asked.sources,
            missing: asked.missing,
        }
    }

    fn page<'a>(change: impl FnOnce(&mut View<'a>)) -> Page {
        let lists: &'a Watchlists = Box::leak(Box::new(Watchlists::seeded()));
        let mut view = View {
            signed_in: true,
            today: &Today::Read(None),
            step: &Step::Choose,
            fault: None,
            full: false,
            picked: picked(lists, None),
            lists,
            reach: Reach::Ready,
            address: "http://127.0.0.1:8888".to_owned(),
            models: vec!["qwen".to_owned()],
            model: Some("qwen".to_owned()),
            reader: None,
            stoppable: true,
        };
        change(&mut view);
        view.page()
    }

    fn has(page: &Page, id: &str) -> bool {
        page.blocks.iter().any(|block| block.id == id)
    }

    fn part<'a>(page: &'a Page, id: &str) -> &'a Part {
        &page.blocks.iter().find(|b| b.id == id).expect("block").part
    }

    #[::core::prelude::v1::test]
    fn a_list_gives_its_nse_shares_once_and_at_most_thirty() {
        let mut lists = Watchlists::seeded();
        let nse = |code: &str| Share::new(Listed::Nse, code).expect("share");
        let itc = nse("ITC");
        let on = crate::underlying::Underlying::of_share(itc).expect("underlying");
        lists.lists[0].items = vec![
            Instrument::NIFTY_FUT,
            Instrument::Share(itc),
            Instrument::Future { underlying: on },
            Instrument::Share(Share::new(Listed::Bse, "TCS").expect("share")),
        ];
        let first = picked(&lists, None);
        assert_eq!((first.shares, first.of), (vec!["ITC".to_owned()], 1));
        lists.lists[0].items = (0..SHARES + 2)
            .map(|n| Instrument::Share(nse(&format!("S{n}"))))
            .collect();
        let first = picked(&lists, Some(9999));
        assert_eq!((first.shares.len(), first.of), (SHARES, SHARES + 2));
        // A scan view has no symbols of its own.
        let scan = lists.lists.iter().find(|list| list.scan.is_some());
        let scan = scan.expect("a scan view").id;
        assert_ne!(picked(&lists, Some(scan)).list, scan);
    }

    #[::core::prelude::v1::test]
    fn what_is_sent_is_shown_before_the_button_that_sends_it() {
        let ready = Step::Ready(Box::new(question()));
        let shown = page(|view| view.step = &ready);
        let at = |id: &str| shown.blocks.iter().position(|b| b.id == id);
        assert!(at("sources") < at("where") && at("where") < at("send"));
        assert!(has(&shown, "lack-0") && has(&shown, "lack-1") && !has(&shown, "given"));
        assert!(has(
            &page(|view| {
                view.step = &ready;
                view.full = true;
            }),
            "given"
        ));
        // Without a Studio or a model there is nothing to send with.
        for (reach, model) in [
            (Reach::Ready, None),
            (Reach::NotConnected, Some("qwen".to_owned())),
        ] {
            let shown = page(|view| {
                view.step = &ready;
                view.reach = reach;
                view.model = model;
            });
            assert!(!has(&shown, "send") && has(&shown, "studio"));
        }
    }

    #[::core::prelude::v1::test]
    fn the_ai_chosen_for_the_news_is_named_and_gets_it() {
        let ready = Step::Ready(Box::new(question()));
        let mut seat = AiSeat {
            provider: "own_server".to_owned(),
            model: "small:4b".to_owned(),
            state: "ready".to_owned(),
            ..AiSeat::default()
        };
        let shown = page(|view| {
            view.step = &ready;
            view.reader = Some(Box::leak(Box::new(seat.clone())));
            // No Studio is needed for it.
            view.reach = Reach::NotConnected;
        });
        let Part::Text { text, .. } = part(&shown, "where") else {
            panic!("no words");
        };
        assert!(text.contains("small:4b") && has(&shown, "send"));
        seat.state = "no_key".to_owned();
        let shown = page(|view| {
            view.step = &ready;
            view.reader = Some(Box::leak(Box::new(seat.clone())));
        });
        assert!(!has(&shown, "send") && has(&shown, "reader"));
    }

    #[::core::prelude::v1::test]
    fn a_kept_brief_shows_its_sources_and_that_nothing_acts_on_it() {
        let pause = json!([{
            "from": "2026-12-30T09:30:00+05:30", "until": "2026-12-30T10:00:00+05:30",
            "symbols": [], "reason": "Results", "sources": ["e1"]
        }]);
        let today = Today::Read(Some(Box::new(kept(pause))));
        let shown = page(|view| view.today = &today);
        let Part::Story { entries } = part(&shown, "pause-list") else {
            panic!("no pauses");
        };
        assert_eq!(
            (entries[0].time.as_str(), entries[0].what.as_str()),
            ("09:30 to 10:00", w::MARKET)
        );
        let Part::Story { entries } = part(&shown, "sources") else {
            panic!("no sources");
        };
        // Only the one with a page opens.
        let presses: Vec<_> = entries.iter().map(|e| e.press.as_deref()).collect();
        assert_eq!(presses, [None, Some("source-n1")]);
        assert!(has(&shown, "note") && has(&shown, "gather"));
        let today = Today::Read(Some(Box::new(kept(json!([])))));
        assert!(has(&page(|view| view.today = &today), "no-pauses"));
    }

    #[::core::prelude::v1::test]
    fn each_step_has_its_page() {
        let first = page(|_| {});
        assert!(has(&first, "none") && has(&first, "gather"));
        let writing = Step::Writing("qwen".to_owned());
        let shown = page(|view| view.step = &writing);
        let Part::Controls { controls } = part(&shown, "stop") else {
            panic!("no controls");
        };
        assert!(matches!(&controls[0], Control::Button { id, .. } if id == press::STOP));
        assert!(has(&page(|view| view.step = &Step::Gathering), "wait"));
        assert!(has(&page(|view| view.signed_in = false), "nothing"));
        assert!(!has(&page(|view| view.today = &Today::Never), "gather"));
        assert!(has(&page(|view| view.fault = Some("why")), "fault"));
        assert_eq!(worded(&Fault::Cut), w::CUT);
    }

    #[::core::prelude::v1::test]
    fn it_reaches_no_order() {
        let source = include_str!("brief.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("order_", "gate"),
            concat!("practice_", "order"),
            concat!("Access::", "Full"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }
}
