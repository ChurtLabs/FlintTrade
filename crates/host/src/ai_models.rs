//! The user's AI providers and the AI of each job: `/v1/ai/models`; what the
//! AIs remember: `/v1/ai/memory`; and the user's documents:
//! `/v1/ai/documents`.
//!
//! The user connects a provider with their key, or with the address of a
//! server they run, and gives a job to one of its models. A model gets the
//! job only once it gave one whole answer in the form the job needs, which
//! is timed, and keeps it only while the provider says the same model
//! answers. What the user chose is in [`FILE`] in the workspace; the keys
//! are in the vault's care ([`flinttrade_store::ai_keys`]) and no answer
//! here ever holds one.
//!
//! - **Chooser**: picks buy, sell or hold for the Practice agent
//!   ([`crate::agent_runs`]). A cloud provider's own rules may not allow
//!   trading alone, so the user reads and accepts a warning first. Until
//!   they chose one, the agent asks Unsloth Studio, as before.
//! - **Reader**: reads the morning's news and events. The news is Upstox's,
//!   whose terms don't say that it may go to another company, so only a
//!   server of the user's own can have this job.
//! - **Helper**: answers the user's own questions about their journal and
//!   documents. The screen shows each whole question and who it goes to
//!   before it is sent, and the host sends it to no one else.
//!
//! An AI that gives no answer costs a new trade and nothing else: stops and
//! closing never wait for one. Nothing here can be asked with an API key or
//! from another device, so no AI can change which AI it is.

mod computer;
mod documents;
mod memory;
mod send;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_engine::Response as Answer;
use flinttrade_engine::mode_switch::automation_caller;
use flinttrade_models::jobs::{Job, Provider, Seat, Seats, Trading, WayIn};
use flinttrade_providers::answer::{self, Fault, Reply};
use flinttrade_providers::ask::{self, ProviderKey};
use flinttrade_providers::fit::{Computer, need};
use flinttrade_providers::place::{Place, Refused};
use flinttrade_store::agent_runs::stamp;
use flinttrade_store::ai_keys::{AiKeyError, AiKeys};
use flinttrade_store::files::save_whole;
use flinttrade_studio::api::{ChatMessage, ChatRequest, Role};
use flinttrade_view::ai_models::{
    AiAnswer, AiModel, AiModelList, AiModels as Shown, AiProvider, AiSeat, AiWarning,
    provider_name, reason,
};
use flinttrade_view::engine::route;
use flinttrade_view::helper::{AiMemory, AiTo};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;
use tokio::sync::OnceCell;

use self::documents::Documents;
use self::send::Sender;
use crate::agent_runs::{ChatHost, Picked, Unanswered};
use crate::engine;
use crate::local::{SignedIn, refuse};
use crate::prices::hub::Clock;
use crate::reply::Body;

/// The user's choices, in the workspace.
pub const FILE: &str = "ai-models.json";

/// How long a list of models may take.
const LIST_LIMIT: Duration = Duration::from_secs(20);
/// How long a test may take: as long as the agent waits.
const TEST_LIMIT: Duration = Duration::from_secs(90);
/// How long a model at the user's own place may take to load first.
const LOAD_LIMIT: Duration = Duration::from_secs(180);
/// How long the reader or the helper may take.
const READ_LIMIT: Duration = Duration::from_secs(300);
/// The longest answer either may be asked for, in tokens.
const LONGEST_ANSWER: u64 = 16_384;
/// The characters of a choice's own name that are shown.
const VERSION_SHOWN: usize = 12;

/// Where each company is; tests put pretend ones here.
pub type Places = Arc<dyn Fn(Provider) -> Option<Place> + Send + Sync>;

/// One good answer, and what was known of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Tested {
    /// The model the provider said answered.
    answers_as: String,
    millis: u64,
    tokens: Option<u64>,
    at: String,
}

/// The file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Chosen {
    seats: Seats,
    chooser: Option<Tested>,
    reader: Option<Tested>,
    /// Left out where there is none, so that older versions keep their file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    helper: Option<Tested>,
}

impl Chosen {
    fn of(&self, job: Job) -> Option<(&Seat, &Tested)> {
        let tested = match job {
            Job::Chooser => self.chooser.as_ref(),
            Job::Reader => self.reader.as_ref(),
            Job::Helper => self.helper.as_ref(),
            Job::Forecaster => None,
        };
        self.seats.get(job).zip(tested)
    }

    fn set(&mut self, job: Job, chosen: Option<(Seat, Tested)>) {
        let (seat, tested) = chosen.unzip();
        self.seats.set(job, seat);
        match job {
            Job::Chooser => self.chooser = tested,
            Job::Reader => self.reader = tested,
            Job::Helper => self.helper = tested,
            Job::Forecaster => {}
        }
    }

    /// The name of one job's exact choice: the AI, and the model behind its
    /// name when it was tested.
    fn version(&self, job: Job) -> String {
        let Some((seat, tested)) = self.of(job) else {
            return String::new();
        };
        let mut alone = Seats::default();
        alone.set(job, Some(seat.clone()));
        let mut version = alone.version();
        version.truncate(VERSION_SHOWN);
        format!("{version}:{}", tested.answers_as)
    }
}

/// A seat that can be asked now: where, and with what.
struct Ready {
    seat: Seat,
    /// `None` for Unsloth Studio, which has its own connection.
    way: Option<(Place, Option<ProviderKey>)>,
}

struct Shared {
    root: PathBuf,
    keys: AiKeys,
    places: Places,
    studio: Arc<dyn ChatHost>,
    clock: Arc<dyn Clock>,
    sender: Sender,
    runtime: Handle,
    signed_in: SignedIn,
    computer: OnceCell<Computer>,
    /// One change of the file at a time.
    changing: Mutex<()>,
    documents: Documents,
}

/// The routes, and the chooser for the agent. Its calls block, so they are
/// made off the runtime's own threads.
#[derive(Clone)]
pub struct AiModels(Arc<Shared>);

impl std::fmt::Debug for AiModels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiModels").finish_non_exhaustive()
    }
}

type Refusal = (StatusCode, String);

fn bad(message: impl Into<String>) -> Refusal {
    (StatusCode::BAD_REQUEST, message.into())
}

fn unkept(error: &AiKeyError) -> Refusal {
    match error {
        AiKeyError::NoVault => (
            StatusCode::CONFLICT,
            "Not saved. FlintTrade encrypts your keys with a vault password, and this computer has none yet. Finish Set up first, in Settings, under System.".to_owned(),
        ),
        error => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("Nothing was changed: {error}."),
        ),
    }
}

const fn code_of(provider: Provider) -> &'static str {
    match provider {
        Provider::Local => "local",
        Provider::OwnServer => "own_server",
        Provider::OpenAi => "open_ai",
        Provider::Claude => "claude",
        Provider::Gemini => "gemini",
        Provider::Grok => "grok",
        Provider::OpenRouter => "open_router",
        Provider::Other => "other",
        Provider::Copilot => "copilot",
    }
}

/// One small question in the form of the agent's.
fn test_question(model: &str) -> ChatRequest {
    let message = |role, content: &str| ChatMessage {
        role,
        content: content.to_owned(),
    };
    let schema = json!({
        "type": "object",
        "properties": {"TEST": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["BUY", "SELL", "HOLD"]},
                "reason": {"type": "string"},
            },
            "required": ["action", "reason"],
            "additionalProperties": false,
        }},
        "required": ["TEST"],
        "additionalProperties": false,
    });
    let messages = vec![
        message(
            Role::System,
            "This is a test of the connection. No trade is made. For each name below, answer BUY, SELL or HOLD with one short reason.",
        ),
        message(Role::User, "TEST: last price 100, unchanged today."),
    ];
    ChatRequest {
        max_tokens: Some(220),
        ..ChatRequest::strict_json(model.to_owned(), messages, "choices", schema, 0)
    }
}

/// Whether `text` answers [`test_question`].
fn passes(text: &str) -> bool {
    let inner = text
        .find('{')
        .zip(text.rfind('}'))
        .and_then(|(from, to)| text.get(from..=to))
        .and_then(|inner| serde_json::from_str::<Value>(inner).ok());
    let action = inner
        .as_ref()
        .and_then(|said| said["TEST"]["action"].as_str());
    action.is_some_and(|action| ["BUY", "SELL", "HOLD"].contains(&action))
}

/// A failed test or list, for the user.
fn told(provider: Provider, fault: Fault) -> Refusal {
    (
        StatusCode::BAD_GATEWAY,
        format!(
            "{}: {}",
            provider_name(code_of(provider)),
            reason(fault.code())
        ),
    )
}

/// What kept Unsloth Studio from answering, by code.
const fn studio_code(why: Unanswered) -> &'static str {
    match why {
        Unanswered::NotConnected => "not_connected",
        Unanswered::NoAnswer => "not_reached",
        Unanswered::Because(code) => code,
    }
}

fn text<'a>(body: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    let text = body.get(key)?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

fn provider_in(body: &Map<String, Value>) -> Result<Provider, Refusal> {
    body.get("provider")
        .and_then(|provider| serde_json::from_value(provider.clone()).ok())
        .ok_or_else(|| bad("Name one of the AI providers."))
}

impl AiModels {
    /// The choices in the workspace at `root`, with the models of `studio`
    /// and the companies at `places`.
    ///
    /// # Errors
    ///
    /// When secure connections can't be set up on this computer.
    pub fn new(
        root: &Path,
        studio: Arc<dyn ChatHost>,
        places: Places,
        clock: Arc<dyn Clock>,
        runtime: Handle,
    ) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Shared {
            root: root.to_path_buf(),
            keys: AiKeys::new(root),
            places,
            studio,
            clock,
            sender: Sender::new()?,
            runtime,
            signed_in: SignedIn::new(root),
            computer: OnceCell::new(),
            changing: Mutex::new(()),
            documents: Documents::new(root),
        })))
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        [route::AI_MODELS, route::AI_MEMORY, route::AI_DOCUMENTS]
            .iter()
            .filter_map(|of| path.strip_prefix(of))
            .any(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// Answers the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match self.0.signed_in.read(request, peer).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        if automation_caller(&request).is_some() {
            return engine::answer(refuse(
                StatusCode::FORBIDDEN,
                "AI settings, notes and documents can be used only from the FlintTrade screen you signed in on. Nothing was changed.",
            ));
        }
        let computer = self.computer().await;
        let routes = self.clone();
        let answer = tokio::task::spawn_blocking(move || routes.answer(&request, &computer)).await;
        engine::answer(
            answer.unwrap_or_else(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR, "Internal error")),
        )
    }

    async fn computer(&self) -> Computer {
        let read = || computer::read(&self.0.root);
        let mut computer = self.0.computer.get_or_init(read).await.clone();
        // All else stays while the host runs.
        computer.disk_free = fs4::available_space(&self.0.root).ok();
        computer
    }

    fn answer(&self, request: &flinttrade_engine::Request, computer: &Computer) -> Answer {
        let body = request.json_object();
        let done = match (&request.method, request.path.as_str()) {
            (&Method::GET, route::AI_MODELS) => Ok(()),
            (&Method::POST, route::AI_CONNECT) => self.connect(&body),
            (&Method::POST, route::AI_DISCONNECT) => self.disconnect(&body),
            (&Method::POST, route::AI_SEAT) => self.seat(&body),
            (&Method::POST, route::AI_ACCEPT) => self.accept(&body),
            (&Method::POST, route::AI_LIST) => {
                return given(self.list(&body, computer));
            }
            (&Method::POST, route::AI_READ) => return given(self.read(&body)),
            (&Method::POST, route::AI_HELP) => return given(self.help(&body)),
            (_, path) if path.starts_with(route::AI_MEMORY) => {
                return given(self.remember(request, &body));
            }
            (&Method::GET, route::AI_DOCUMENTS) => return given(self.0.documents.list()),
            (&Method::POST, route::AI_DOCUMENTS_ADD) => {
                let _one = self.changing();
                return given(self.0.documents.add(&body, self.0.clock.now()));
            }
            (&Method::POST, route::AI_DOCUMENTS_REMOVE) => {
                let _one = self.changing();
                return given(self.0.documents.remove(&body));
            }
            (&Method::POST, route::AI_DOCUMENTS_SEARCH) => {
                return given(self.0.documents.search(&body));
            }
            _ => Err((StatusCode::NOT_FOUND, "Not found".to_owned())),
        };
        given(done.and_then(|()| self.shown(computer)))
    }

    fn changing(&self) -> MutexGuard<'_, ()> {
        let changing = self.0.changing.lock();
        changing.unwrap_or_else(PoisonError::into_inner)
    }

    fn chosen(&self) -> Result<Chosen, Refusal> {
        let unread = || {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                reason("unreadable_settings").to_owned(),
            )
        };
        match std::fs::read(self.0.root.join(FILE)) {
            Ok(text) => serde_json::from_slice(&text).map_err(|_| unread()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Chosen::default()),
            Err(_) => Err(unread()),
        }
    }

    /// Changes the file as it stands now.
    fn change(&self, how: impl FnOnce(&mut Chosen) -> Result<(), Refusal>) -> Result<(), Refusal> {
        let _one = self.changing();
        let mut chosen = self.chosen()?;
        how(&mut chosen)?;
        let unsaved = || {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Your choice could not be saved. Nothing was changed.".to_owned(),
            )
        };
        let text = serde_json::to_vec_pretty(&chosen).map_err(|_| unsaved())?;
        save_whole(&self.0.root.join(FILE), &text).map_err(|_| unsaved())
    }

    fn shown(&self, computer: &Computer) -> Result<Shown, Refusal> {
        let connected = self.0.keys.connected().map_err(|error| unkept(&error))?;
        let chosen = self.chosen()?;
        let provider = |provider: Provider| {
            let code = code_of(provider);
            let kept = connected.get(code);
            AiProvider {
                code: code.to_owned(),
                open: provider == Provider::Local
                    || provider.open(WayIn::Key).is_ok()
                    || provider.open(WayIn::None).is_ok(),
                own: provider.is_own(),
                has_address: provider.has_address(),
                needs_key: !provider.is_own(),
                address: kept.and_then(|kept| kept.address.clone()),
                connected: kept.is_some(),
                has_key: kept.is_some_and(|kept| kept.has_key),
                warning: provider.warning().map(|warning| AiWarning {
                    code: warning.code.to_owned(),
                    rules: warning.rules.to_owned(),
                    read_on: warning.read_on.to_owned(),
                }),
            }
        };
        let seat = |job: Job| {
            let (seat, tested) = chosen.of(job)?;
            let state = self.ready(&chosen, job).err().unwrap_or("ready");
            Some(AiSeat {
                provider: code_of(seat.provider()).to_owned(),
                model: seat.model().to_owned(),
                state: state.to_owned(),
                version: chosen.version(job).chars().take(VERSION_SHOWN).collect(),
                answers_as: tested.answers_as.clone(),
                millis: tested.millis,
                tokens: tested.tokens,
                tested_at: tested.at.clone(),
            })
        };
        Ok(Shown {
            providers: Provider::ALL.into_iter().map(provider).collect(),
            chooser: seat(Job::Chooser),
            reader: seat(Job::Reader),
            helper: seat(Job::Helper),
            computer: computer::shown(computer),
        })
    }

    /// Where `provider` is and the key to ask it with, or why it can't be
    /// asked, by code.
    fn way(
        &self,
        provider: Provider,
        tested_at: Option<&str>,
    ) -> Result<(Place, Option<ProviderKey>), &'static str> {
        let code = code_of(provider);
        let connected = self.0.keys.connected().map_err(|_| "no_key")?;
        let kept = connected.get(code).ok_or("no_key")?;
        let place = if provider.has_address() {
            let address = kept.address.as_deref().ok_or("no_key")?;
            if tested_at.is_some_and(|tested| tested != address) {
                return Err("moved");
            }
            Place::typed(provider, address).map_err(|_| "moved")?
        } else {
            (self.0.places)(provider).ok_or("no_key")?
        };
        let key = self.0.keys.key(code).map_err(|_| "no_key")?;
        let key = key.and_then(|key| ProviderKey::parse(&key));
        if key.is_none() && (kept.has_key || !provider.is_own()) {
            return Err("no_key");
        }
        Ok((place, key))
    }

    /// The AI of `job`, if it may be asked now; else why not, by code.
    fn ready(&self, chosen: &Chosen, job: Job) -> Result<Ready, &'static str> {
        let (seat, _) = chosen.of(job).ok_or("unreadable_settings")?;
        if job == Job::Chooser && chosen.seats.trading() != Trading::Alone {
            return Err("warn_first");
        }
        if job == Job::Reader && !seat.provider().is_own() {
            return Err("unreadable_settings");
        }
        let way = match seat.provider() {
            Provider::Local => None,
            provider => Some(self.way(provider, seat.address())?),
        };
        Ok(Ready {
            seat: seat.clone(),
            way,
        })
    }

    fn send(
        &self,
        provider: Provider,
        request: ask::Request,
        limit: Duration,
    ) -> Result<(u16, Vec<u8>), Fault> {
        let sent = self.0.sender.send(provider.is_own(), request, limit);
        self.0.runtime.block_on(sent)
    }

    /// Asks one AI once.
    fn ask(
        &self,
        ready: &Ready,
        asked: &ChatRequest,
        limit: Duration,
    ) -> Result<Reply, &'static str> {
        let Some((place, key)) = &ready.way else {
            let studio = &self.0.studio;
            let loaded = studio.models().map_err(studio_code)?;
            if !loaded.contains(&asked.model) {
                return Err("not_loaded");
            }
            let text = studio.chat(asked, limit).map_err(studio_code)?;
            return Ok(Reply {
                text,
                model: asked.model.clone(),
                tokens: None,
            });
        };
        let request = ask::chat(place, key.as_ref(), asked).ok_or("no_such_model")?;
        let (status, body) = self
            .send(ready.seat.provider(), request, limit)
            .map_err(Fault::code)?;
        answer::chat(place.speech(), status, &body).map_err(Fault::code)
    }

    fn connect(&self, body: &Map<String, Value>) -> Result<(), Refusal> {
        let provider = provider_in(body)?;
        let code = code_of(provider);
        let key = match text(body, "key") {
            None => None,
            Some(key) => Some(ProviderKey::parse(key).ok_or_else(|| {
                bad("This doesn't look like a key. Copy the whole key, on one line.")
            })?),
        };
        let way_in = if key.is_some() {
            WayIn::Key
        } else {
            WayIn::None
        };
        if provider == Provider::Local {
            return Err(bad("Connect Unsloth Studio in its own window."));
        }
        provider.open(way_in).map_err(|_| {
            bad(if provider == Provider::Copilot {
                "FlintTrade can't use this provider yet: its rules have not been read."
            } else {
                "This provider needs your key."
            })
        })?;
        let place = if provider.has_address() {
            let typed = text(body, "address").ok_or_else(|| bad("Type the server's address."))?;
            Place::typed(provider, typed).map_err(|why| {
                bad(match why {
                    Refused::NotAnAddress => "This is not an address. It looks like http://127.0.0.1:11434/v1.",
                    Refused::Unencrypted => "Without https, FlintTrade reaches only this computer and private networks.",
                    Refused::NotOwn => "A server of your own is on this computer or a private network. For one on the internet, choose another cloud provider.",
                    Refused::NotHttps => "A cloud provider's address starts with https.",
                })
            })?
        } else {
            (self.0.places)(provider).ok_or_else(|| bad("FlintTrade can't use this provider."))?
        };
        // Nothing is kept until it is known to work.
        let (status, answer) = self
            .send(provider, ask::models(&place, key.as_ref()), LIST_LIMIT)
            .map_err(|fault| told(provider, fault))?;
        answer::models(place.speech(), status, &answer).map_err(|fault| told(provider, fault))?;
        let address = provider.has_address().then(|| place.base());
        let key = key.as_ref().map(ProviderKey::expose);
        self.0
            .keys
            .keep(code, address, key)
            .map_err(|error| unkept(&error))
    }

    fn disconnect(&self, body: &Map<String, Value>) -> Result<(), Refusal> {
        let code = code_of(provider_in(body)?);
        self.0.keys.forget(code).map_err(|error| unkept(&error))?;
        Ok(())
    }

    fn list(&self, body: &Map<String, Value>, computer: &Computer) -> Result<AiModelList, Refusal> {
        let provider = provider_in(body)?;
        let unready = |code| (StatusCode::CONFLICT, reason(code).to_owned());
        let mut remaining_usd = None;
        let (models, here) = if provider == Provider::Local {
            let models = self.0.studio.models();
            (models.map_err(|why| unready(studio_code(why)))?, false)
        } else {
            let (place, key) = self.way(provider, None).map_err(unready)?;
            let (status, answer) = self
                .send(provider, ask::models(&place, key.as_ref()), LIST_LIMIT)
                .map_err(|fault| told(provider, fault))?;
            let models = answer::models(place.speech(), status, &answer)
                .map_err(|fault| told(provider, fault))?;
            if let Some(key) = &key
                && let Some(request) = ask::remaining(&place, key)
                && let Ok((status, answer)) = self.send(provider, request, LIST_LIMIT)
            {
                remaining_usd = answer::remaining(status, &answer);
            }
            let here = ["//127.", "//localhost", "//[::1]"]
                .iter()
                .any(|here| place.base().contains(here));
            (models, here && provider.is_own())
        };
        let models = models.into_iter().map(|id| AiModel {
            // Only what runs here says anything about this computer.
            fit: here
                .then(|| computer.fit(need(&id)?))
                .flatten()
                .map(|fit| computer::code(fit).to_owned()),
            id,
        });
        Ok(AiModelList {
            models: models.collect(),
            remaining_usd,
        })
    }

    fn seat(&self, body: &Map<String, Value>) -> Result<(), Refusal> {
        let job = match text(body, "job") {
            Some("chooser") => Job::Chooser,
            Some("reader") => Job::Reader,
            Some("helper") => Job::Helper,
            _ => return Err(bad("Name the job: chooser, reader or helper.")),
        };
        if body.get("provider").is_none_or(Value::is_null) {
            return self.change(|chosen| {
                chosen.set(job, None);
                Ok(())
            });
        }
        let provider = provider_in(body)?;
        if job == Job::Reader && !provider.is_own() {
            return Err(bad(
                "The news comes from Upstox, whose terms don't say it may go to another company. Choose a model on your own computer.",
            ));
        }
        let model = text(body, "model").ok_or_else(|| bad("Name the model."))?;
        let unready = |code| (StatusCode::CONFLICT, reason(code).to_owned());
        let way = match provider {
            Provider::Local => None,
            provider => Some(self.way(provider, None).map_err(unready)?),
        };
        let has_key = way.as_ref().is_some_and(|(_, key)| key.is_some());
        let way_in = if has_key { WayIn::Key } else { WayIn::None };
        let address = way
            .as_ref()
            .filter(|_| provider.has_address())
            .map(|(place, _)| place.base());
        let seat = Seat::at(provider, way_in, model, address)
            .map_err(|error| bad(format!("Not chosen: {error}.")))?;
        let ready = Ready { seat, way };
        let tested = self.test(&ready).map_err(|code| {
            (
                StatusCode::BAD_GATEWAY,
                format!("{model} was not chosen. {}", reason(code)),
            )
        })?;
        self.change(|chosen| {
            chosen.set(job, Some((ready.seat, tested)));
            Ok(())
        })
    }

    /// One real answer, timed.
    fn test(&self, ready: &Ready) -> Result<Tested, &'static str> {
        let question = test_question(ready.seat.model());
        if ready.seat.provider().is_own() {
            // It may be loaded first, which the agent doesn't wait for at
            // each look.
            self.ask(ready, &question, LOAD_LIMIT)?;
        }
        let began = Instant::now();
        let reply = self.ask(ready, &question, TEST_LIMIT)?;
        if !passes(&reply.text) {
            return Err("not_able");
        }
        Ok(Tested {
            answers_as: reply.model,
            millis: u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
            tokens: reply.tokens,
            at: stamp(self.0.clock.now()),
        })
    }

    fn accept(&self, body: &Map<String, Value>) -> Result<(), Refusal> {
        let provider = provider_in(body)?;
        self.change(|chosen| {
            let shown = provider.warning().filter(|warning| {
                text(body, "code") == Some(warning.code)
                    && text(body, "read_on") == Some(warning.read_on)
            });
            if shown.is_some_and(|shown| chosen.seats.accept(shown)) {
                return Ok(());
            }
            Err((
                StatusCode::CONFLICT,
                "This is not the warning of the AI you chose. Open the page again and read it there.".to_owned(),
            ))
        })
    }

    /// Asks the AI of `job` for the version the caller started with, and
    /// takes the answer only from the model that was tested.
    fn job(
        &self,
        job: Job,
        version: Option<&str>,
        mut asked: ChatRequest,
        limit: Duration,
    ) -> Result<Reply, &'static str> {
        let chosen = self.chosen().map_err(|_| "unreadable_settings")?;
        if version.is_some_and(|version| version != chosen.version(job)) {
            return Err("changed");
        }
        let ready = self.ready(&chosen, job)?;
        let (seat, tested) = chosen.of(job).ok_or("unreadable_settings")?;
        seat.model().clone_into(&mut asked.model);
        let reply = self.ask(&ready, &asked, limit)?;
        if reply.model != tested.answers_as {
            return Err("another_model");
        }
        Ok(reply)
    }

    /// The notes, after any change asked for.
    fn remember(
        &self,
        request: &flinttrade_engine::Request,
        body: &Map<String, Value>,
    ) -> Result<AiMemory, Refusal> {
        let _one = self.changing();
        let root = &self.0.root;
        match (&request.method, request.path.as_str()) {
            (&Method::GET, route::AI_MEMORY) => memory::read(root),
            (&Method::POST, route::AI_MEMORY_ADD) => memory::add(root, body, self.0.clock.now()),
            (&Method::POST, route::AI_MEMORY_FORGET) => memory::forget(root, body),
            _ => Err((StatusCode::NOT_FOUND, "Not found".to_owned())),
        }
    }

    /// A question from `rules`, `question`, `schema` and `max_tokens`, with
    /// no model named yet.
    fn question(body: &Map<String, Value>) -> Result<ChatRequest, Refusal> {
        let wrong = || bad("The question is not whole.");
        let message = |role, key| {
            let content = text(body, key).ok_or_else(wrong)?.to_owned();
            Ok::<_, Refusal>(ChatMessage { role, content })
        };
        let messages = vec![
            message(Role::System, "rules")?,
            message(Role::User, "question")?,
        ];
        let schema = body.get("schema").filter(|schema| schema.is_object());
        let most = body.get("max_tokens").and_then(Value::as_u64);
        let most = most.filter(|most| (1..=LONGEST_ANSWER).contains(most));
        let (schema, most) = schema.zip(most).ok_or_else(wrong)?;
        Ok(ChatRequest {
            max_tokens: u32::try_from(most).ok(),
            ..ChatRequest::strict_json(String::new(), messages, "answer", schema.clone(), 0)
        })
    }

    /// Asks the helper, only if it is who the person was told.
    fn help(&self, body: &Map<String, Value>) -> Result<AiAnswer, Refusal> {
        let mut asked = Self::question(body)?;
        let to = body.get("to").cloned().unwrap_or_default();
        let to: AiTo = serde_json::from_value(to).map_err(|_| bad("Say who it goes to."))?;
        let chosen = self.chosen()?;
        let seat = chosen.of(Job::Helper).map(|(seat, _)| seat);
        let now = seat.map_or(("local", ""), |seat| {
            (code_of(seat.provider()), seat.model())
        });
        if now != (to.provider.as_str(), to.model.as_str()) {
            return Err((
                StatusCode::CONFLICT,
                "You have chosen another AI since. Nothing was sent. Look again at where it goes, then send it.".to_owned(),
            ));
        }
        let failed = |code| (StatusCode::BAD_GATEWAY, reason(code).to_owned());
        if seat.is_some() {
            // For the very choice looked at above, if it changes meanwhile.
            let version = chosen.version(Job::Helper);
            let reply = self.job(Job::Helper, Some(&version), asked, READ_LIMIT);
            let reply = reply.map_err(failed)?;
            return Ok(AiAnswer {
                text: reply.text,
                model: reply.model,
            });
        }
        let studio = &self.0.studio;
        let model = studio
            .pick("")
            .map_err(|why| (StatusCode::CONFLICT, why))?
            .model;
        model.clone_into(&mut asked.model);
        let text = studio
            .chat(&asked, READ_LIMIT)
            .map_err(|why| failed(studio_code(why)))?;
        Ok(AiAnswer { text, model })
    }

    fn read(&self, body: &Map<String, Value>) -> Result<AiAnswer, Refusal> {
        let asked = Self::question(body)?;
        if self.chosen()?.of(Job::Reader).is_none() {
            return Err((
                StatusCode::CONFLICT,
                "You have not chosen an AI to read the news.".to_owned(),
            ));
        }
        let reply = self.job(Job::Reader, None, asked, READ_LIMIT);
        let reply = reply.map_err(|code| (StatusCode::BAD_GATEWAY, reason(code).to_owned()))?;
        Ok(AiAnswer {
            text: reply.text,
            model: reply.model,
        })
    }
}

fn given<T: Serialize>(result: Result<T, Refusal>) -> Answer {
    match result {
        Ok(data) => Answer::new(StatusCode::OK, json!({"status": "success", "data": data})),
        Err((status, message)) => refuse(status, &message),
    }
}

/// The agent's AI: the chooser, else whatever Unsloth Studio has loaded.
impl ChatHost for AiModels {
    fn models(&self) -> Result<Vec<String>, Unanswered> {
        self.0.studio.models()
    }

    fn chat(&self, asked: &ChatRequest, limit: Duration) -> Result<String, Unanswered> {
        self.0.studio.chat(asked, limit)
    }

    fn pick(&self, wanted: &str) -> Result<Picked, String> {
        let chosen = self.chosen().map_err(|(_, why)| why)?;
        if chosen.seats.get(Job::Chooser).is_none() {
            return self.0.studio.pick(wanted);
        }
        let ready = self.ready(&chosen, Job::Chooser);
        let seat = ready.map_err(|code| reason(code).to_owned())?.seat;
        let provider = code_of(seat.provider());
        if !wanted.is_empty() && wanted != seat.model() {
            return Err(format!(
                "You chose {} at {} for trading. Change it in Settings, under AI models.",
                seat.model(),
                provider_name(provider)
            ));
        }
        Ok(Picked {
            model: seat.model().to_owned(),
            provider: provider.to_owned(),
            version: chosen.version(Job::Chooser),
        })
    }

    fn remembered(&self) -> Vec<String> {
        let _one = self.changing();
        let notes = memory::read(&self.0.root).map(|memory| memory.notes);
        // An AI without its notes still trades within the same limits.
        let notes = notes.unwrap_or_default();
        notes.into_iter().map(|note| note.text).collect()
    }

    fn chat_as(
        &self,
        picked: &Picked,
        asked: &ChatRequest,
        limit: Duration,
    ) -> Result<String, Unanswered> {
        if picked.version.is_empty() {
            return self.0.studio.chat(asked, limit);
        }
        self.job(Job::Chooser, Some(&picked.version), asked.clone(), limit)
            .map(|reply| reply.text)
            .map_err(Unanswered::Because)
    }
}
