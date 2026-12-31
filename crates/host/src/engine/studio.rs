//! The decision model's connection to Unsloth Studio, for the Rust order
//! routes.
//!
//! The desk hands over three things on [`STUDIO_PATH`]: Studio's address,
//! the model's exact name, and Studio's own answer to making the
//! inference-only `FlintTrade orders` key. The user's full key never comes
//! here. The order key is taken only from that answer, so it is always one
//! Studio itself made inference-only; it is held in memory only, never
//! written, logged or given back, and gone on a restart, after which new
//! orders are refused until the desk hands one over again.
//!
//! - A model is ready only once a warm-up decision that names it came back.
//!   While it is not, [`StudioModel::keep_ready`] asks again every
//!   [`RETRY_EVERY`], never inside an order.
//! - An order's decision is asked once, for at most [`ORDER_LIMIT`]. One
//!   that shows the model or Studio down takes it out of use at once.
//! - No redirect is followed and no proxy is used, so the key goes only to
//!   the address that passed the Studio crate's rules. `https` checks the
//!   certificate, with no way to skip it.
//!
//! No answer carries the model file's digest, so FlintTrade hashes the files
//! itself ([`super::model_files`]) when the desk also names the folder of the
//! pinned checkpoint, in a Studio on this computer. They are hashed before
//! the model is asked anything and compared again at each order. Files that
//! are not the pinned ones, or that changed, take the model out of use until
//! it is handed over again. Any other model stands as unverified and admits
//! Practice orders only. No Live qualification is kept yet, so no model
//! admits a Live one.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_core::codes::Side;
use flinttrade_core::safety::decision_model::{DigestCheck, ModelState};
use flinttrade_engine::decision::{DecisionHost, Standing, request_for};
use flinttrade_engine::mode_switch::automation_caller;
use flinttrade_engine::session::{Session, TokenVerifier, session};
use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::{ChatCompletion, ChatRequest, CreatedKey, FinishReason, ModelList};
use flinttrade_studio::client::{Client, Method as StudioMethod, read};
use flinttrade_studio::decision::{
    DecisionAnswer, DecisionFailure, DecisionRequest, DownReason, Transport, check_model_name,
    read_decision,
};
use flinttrade_studio::key::DecisionKey;
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::sync::Notify;

use super::model_files::{self, Checked, Fault, LAYA, Pin};
use crate::agent_runs::{ChatHost, Unanswered};

/// Where the desk hands the connection over (`PUT`), reads how it stands
/// (`GET`) and takes it back (`DELETE`).
pub const STUDIO_PATH: &str = "/api/v1/decision-model/studio";

/// How long one order waits for its decision.
pub const ORDER_LIMIT: Duration = Duration::from_secs(3);

/// How long a warm-up decision may take: it may load the model.
pub const WARM_UP_LIMIT: Duration = Duration::from_secs(30);

/// How often a model that is not ready is asked again.
pub const RETRY_EVERY: Duration = Duration::from_secs(5);

/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 1_000_000;

/// The note a warm-up decision reads.
const WARM_UP_NOTE: &str = "Buying the breakout above the opening range high.";

struct Link {
    client: Client,
    key: DecisionKey,
    model: String,
    files: Mutex<Files>,
}

/// What is known of a model's files.
#[derive(Debug, Clone)]
enum Files {
    /// No folder was named: they can't be checked.
    Unknown,
    /// Still to be hashed.
    Due(PathBuf),
    /// The pinned ones, as they were when hashed.
    Pinned(Checked),
    /// Not the pinned ones.
    Refused(Fault),
}

impl Link {
    fn files(&self) -> MutexGuard<'_, Files> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hashes files that are due; whether the model may be asked.
    fn check(&self, pin: &Pin) -> bool {
        let due = match &*self.files() {
            Files::Due(folder) => Some(folder.clone()),
            Files::Refused(_) => return false,
            Files::Unknown | Files::Pinned(_) => None,
        };
        if let Some(folder) = due {
            // Not under the lock: it takes seconds.
            let found = model_files::check(&folder, pin);
            *self.files() = found.map_or_else(Files::Refused, Files::Pinned);
        }
        self.digest(pin) != DigestCheck::Mismatch
    }

    /// Where the files stand now. A change stays one.
    fn digest(&self, pin: &Pin) -> DigestCheck {
        let mut files = self.files();
        if let Files::Pinned(checked) = &*files
            && !checked.holds()
        {
            eprintln!("flinttrade-host: the decision model's files changed; it is out of use");
            *files = Files::Refused(Fault::Changed);
        }
        match &*files {
            Files::Pinned(_) => DigestCheck::Verified {
                sha256: pin.weights().to_owned(),
            },
            Files::Refused(_) => DigestCheck::Mismatch,
            Files::Unknown | Files::Due(_) => DigestCheck::Unverifiable,
        }
    }

    fn files_code(&self) -> &'static str {
        match &*self.files() {
            Files::Unknown => "unchecked",
            Files::Due(_) => "checking",
            Files::Pinned(_) => "pinned",
            Files::Refused(fault) => fault.code(),
        }
    }
}

struct Slot {
    /// Counts the hand-overs, so an answer to an earlier one changes nothing.
    generation: u64,
    link: Option<Arc<Link>>,
    state: ModelState,
}

/// The decision model in the Studio the desk connected.
pub struct StudioModel {
    http: reqwest::Client,
    runtime: Handle,
    pin: Pin,
    slot: Mutex<Slot>,
    linked: Notify,
}

impl std::fmt::Debug for StudioModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StudioModel").finish_non_exhaustive()
    }
}

/// Where `failure` leaves the model; `None` when it is about one order only.
fn state_after(failure: &DecisionFailure) -> Option<ModelState> {
    Some(match failure {
        DecisionFailure::Order(_) => return None,
        DecisionFailure::StillLoading { .. } => ModelState::StillLoading,
        DecisionFailure::Down(reason) => match reason {
            DownReason::NotRunning | DownReason::TimedOut => ModelState::StudioDown,
            DownReason::ApiOff => ModelState::ApiOff,
            DownReason::KeyRefused => ModelState::KeyRefused,
            // The order key reaches this route, for the configured model
            // only: a 403 is another model configured in Studio.
            DownReason::Forbidden | DownReason::UnknownModel(_) | DownReason::WrongModel { .. } => {
                ModelState::WrongModel
            }
            DownReason::GpuBusy => ModelState::GpuBusy,
            DownReason::LoadFailed(_) | DownReason::Unreadable | DownReason::Failed(_) => {
                ModelState::Failed
            }
        },
    })
}

const fn state_code(state: ModelState) -> &'static str {
    match state {
        ModelState::StudioDown => "studio_down",
        ModelState::ApiOff => "api_off",
        ModelState::KeyRefused => "key_refused",
        ModelState::NotReady => "not_ready",
        ModelState::StillLoading => "still_loading",
        ModelState::WrongModel => "wrong_model",
        ModelState::GpuBusy => "gpu_busy",
        ModelState::Failed => "failed",
        ModelState::Ready => "ready",
    }
}

fn fault(error: &reqwest::Error) -> DecisionFailure {
    DecisionFailure::of_transport(if error.is_timeout() {
        Transport::TimedOut
    } else if error.is_connect() {
        Transport::NotRunning
    } else {
        Transport::Broken
    })
}

impl StudioModel {
    /// A model with no Studio connected, asked on `runtime`. Its decisions
    /// block, so the engine's routes run off the runtime's own threads.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(runtime: Handle) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            // `localhost` is this computer and never looked up.
            .resolve("localhost", SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .build()?;
        Ok(Self {
            http,
            runtime,
            pin: LAYA,
            slot: Mutex::new(Slot {
                generation: 0,
                link: None,
                state: ModelState::NotReady,
            }),
            linked: Notify::new(),
        })
    }

    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn replace(&self, link: Option<Link>) {
        let mut slot = self.slot();
        slot.generation += 1;
        slot.link = link.map(Arc::new);
        slot.state = ModelState::NotReady;
        drop(slot);
        self.linked.notify_one();
    }

    fn settle(&self, generation: u64, state: ModelState) {
        let mut slot = self.slot();
        if slot.generation == generation {
            slot.state = state;
        }
    }

    async fn ask(
        &self,
        link: &Link,
        asked: &DecisionRequest,
        limit: Duration,
    ) -> Result<DecisionAnswer, DecisionFailure> {
        let unsent = || DecisionFailure::Down(DownReason::Unreadable);
        let request = link.client.decide(&link.key, asked).map_err(|_| unsent())?;
        if request.method != StudioMethod::Post {
            return Err(unsent());
        }
        let (status, retry_after, body) = self.send(request, limit).await?;
        read_decision(asked, status, retry_after, &body)
    }

    /// Sends `request` once: its status, how long Studio asks to wait and
    /// the answer.
    async fn send(
        &self,
        request: flinttrade_studio::client::Request,
        limit: Duration,
    ) -> Result<(u16, Option<u64>, Vec<u8>), DecisionFailure> {
        let unsent = || DecisionFailure::Down(DownReason::Unreadable);
        let mut call = match request.method {
            StudioMethod::Post => self.http.post(&request.url),
            StudioMethod::Get => self.http.get(&request.url),
            _ => return Err(unsent()),
        }
        .timeout(limit);
        for (name, value) in &request.headers {
            let mut value = reqwest::header::HeaderValue::from_str(value).map_err(|_| unsent())?;
            value.set_sensitive(true);
            call = call.header(*name, value);
        }
        let mut response = call
            .body(request.body.unwrap_or_default())
            .send()
            .await
            .map_err(|error| fault(&error))?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|text| text.trim().parse().ok());
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| fault(&error))? {
            if body.len() + chunk.len() > ANSWER_LIMIT {
                return Err(DecisionFailure::of_transport(Transport::Broken));
            }
            body.extend_from_slice(&chunk);
        }
        Ok((status, retry_after, body))
    }

    fn link(&self) -> Option<Arc<Link>> {
        self.slot().link.clone()
    }

    /// Asks for a warm-up decision when a connected model is not ready.
    async fn warm_up(&self) {
        let (generation, link) = {
            let slot = self.slot();
            match &slot.link {
                Some(link) if slot.state != ModelState::Ready => {
                    (slot.generation, Arc::clone(link))
                }
                _ => return,
            }
        };
        // Asking may load the model, so its files are checked first.
        let (pin, files) = (self.pin, Arc::clone(&link));
        let fit = tokio::task::spawn_blocking(move || files.check(&pin)).await;
        if !fit.unwrap_or(false) {
            return;
        }
        let asked = request_for(&link.model, Side::Buy, WARM_UP_NOTE);
        match self.ask(&link, &asked, WARM_UP_LIMIT).await {
            Ok(_) => self.settle(generation, ModelState::Ready),
            Err(failure) => {
                if let Some(state) = state_after(&failure) {
                    self.settle(generation, state);
                }
            }
        }
    }

    /// Keeps a connected model ready: warms it up at once when the desk
    /// hands one over, and every [`RETRY_EVERY`] while it is not ready.
    pub async fn keep_ready(self: Arc<Self>) {
        loop {
            self.warm_up().await;
            let _ = tokio::time::timeout(RETRY_EVERY, self.linked.notified()).await;
        }
    }

    fn status(&self) -> flinttrade_engine::Response {
        let slot = self.slot();
        let state = slot.link.as_ref().map(|_| state_code(slot.state));
        let model = slot.link.as_ref().map(|link| link.model.as_str());
        let files = slot.link.as_ref().map(|link| {
            link.digest(&self.pin);
            link.files_code()
        });
        flinttrade_engine::Response::new(
            StatusCode::OK,
            json!({
                "status": "success",
                "data": {"connected": slot.link.is_some(), "model": model, "state": state, "files": files},
            }),
        )
    }

    /// How the model stands, for the operator's status: `ready` when it can
    /// decide on an order now, else `down` with why.
    #[must_use]
    pub fn told(&self) -> Value {
        let reason = match self.standing() {
            None => Some("not_connected"),
            Some(standing) if standing.digest == DigestCheck::Mismatch => Some("wrong_files"),
            Some(standing) if standing.state == ModelState::Ready => None,
            Some(standing) => Some(state_code(standing.state)),
        };
        json!({
            "status": if reason.is_none() { "ready" } else { "down" },
            "reason_code": reason,
            "live_qualified": false,
        })
    }

    fn connect(&self, body: &[u8]) -> flinttrade_engine::Response {
        let refused = |code, message| {
            flinttrade_engine::Response::coded(StatusCode::BAD_REQUEST, code, message)
        };
        // The parse error could quote the key, so it is dropped unread.
        let Ok(handed) = serde_json::from_slice::<HandOver>(body) else {
            return refused(
                "studio_link_unreadable",
                "Not connected. Send the address, the model and Unsloth Studio's key answer.",
            );
        };
        let Ok(address) = StudioAddress::parse(&handed.address) else {
            return refused(
                "studio_address_refused",
                "Not connected. FlintTrade doesn't send a key to this address.",
            );
        };
        if check_model_name(&handed.model).is_err() {
            return refused(
                "studio_model_refused",
                "Not connected. Name one decision model exactly.",
            );
        }
        let Some(key) = handed.created_key.into_decision_key() else {
            return refused(
                "studio_key_refused",
                "Not connected. The order key must be an active inference-only key.",
            );
        };
        let files = match handed.folder {
            None => Files::Unknown,
            Some(folder)
                if address.is_this_computer()
                    && handed.model == self.pin.model
                    && folder.is_absolute()
                    && folder
                        .file_name()
                        .is_some_and(|name| name == self.pin.folder) =>
            {
                Files::Due(folder)
            }
            Some(_) => {
                return refused(
                    "studio_folder_refused",
                    "Not connected. FlintTrade can check only the files of its own Laya model, in Unsloth Studio on this computer.",
                );
            }
        };
        self.replace(Some(Link {
            files: Mutex::new(files),
            client: Client::new(address),
            key,
            model: handed.model,
        }));
        self.status()
    }

    /// Answers [`STUDIO_PATH`]: a full sign-in session from a screen only,
    /// never the REST API key.
    #[must_use]
    pub fn answer(
        &self,
        verifier: &dyn TokenVerifier,
        request: &flinttrade_engine::Request,
    ) -> flinttrade_engine::Response {
        if automation_caller(request).is_some() {
            return flinttrade_engine::Response::coded(
                StatusCode::FORBIDDEN,
                "studio_link_screen_only",
                "The decision model can be connected only from the FlintTrade screen you signed in on. Nothing was changed.",
            );
        }
        if !session(verifier, request).is_some_and(|session| Session::is_full_session(&session)) {
            return flinttrade_engine::Response::error(
                StatusCode::UNAUTHORIZED,
                "Authentication required. Provide a valid JWT",
            );
        }
        match request.method {
            Method::PUT => self.connect(&request.body),
            Method::DELETE => {
                self.replace(None);
                self.status()
            }
            _ => self.status(),
        }
    }
}

/// What the desk hands over. The key inside is wiped when dropped.
#[derive(Deserialize)]
struct HandOver {
    address: String,
    model: String,
    created_key: CreatedKey,
    /// The pinned model's folder on this computer, to have its files checked.
    folder: Option<PathBuf>,
}

/// Whether `method` on `path` is this module's.
#[must_use]
pub fn serves(method: &Method, path: &str) -> bool {
    path == STUDIO_PATH && matches!(*method, Method::GET | Method::PUT | Method::DELETE)
}

/// The agent's question goes to a chat model loaded in the same Studio, with
/// the same inference-only key. The decision model itself is never asked it.
impl ChatHost for StudioModel {
    fn models(&self) -> Result<Vec<String>, Unanswered> {
        let link = self.link().ok_or(Unanswered::NotConnected)?;
        let request = link.client.agent_models(&link.key);
        let request = request.map_err(|_| Unanswered::NoAnswer)?;
        let asked = self.send(request, ORDER_LIMIT);
        let (status, _, body) = self
            .runtime
            .block_on(asked)
            .map_err(|_| Unanswered::NoAnswer)?;
        let list: ModelList = read(status, &body).map_err(|_| Unanswered::NoAnswer)?;
        Ok(list
            .data
            .into_iter()
            .filter(|model| model.loaded && model.id != link.model)
            .map(|model| model.id)
            .collect())
    }

    fn chat(&self, asked: &ChatRequest, limit: Duration) -> Result<String, Unanswered> {
        let link = self.link().ok_or(Unanswered::NotConnected)?;
        let request = link.client.agent_chat(&link.key, asked);
        let request = request.map_err(|_| Unanswered::NoAnswer)?;
        let (status, _, body) = self
            .runtime
            .block_on(self.send(request, limit))
            .map_err(|_| Unanswered::NoAnswer)?;
        let answer: ChatCompletion = read(status, &body).map_err(|_| Unanswered::NoAnswer)?;
        // Cut short, it is not the whole of what the model chose.
        if answer.choices.first().map(|choice| choice.finish_reason) != Some(FinishReason::Stop) {
            return Err(Unanswered::NoAnswer);
        }
        let text = answer.text().map(str::to_owned);
        text.ok_or(Unanswered::NoAnswer)
    }
}

impl DecisionHost for StudioModel {
    fn standing(&self) -> Option<Standing> {
        let slot = self.slot();
        slot.link.as_ref().map(|link| Standing {
            model: link.model.clone(),
            state: slot.state,
            digest: link.digest(&self.pin),
            note_limit: None,
            live_qualified: false,
        })
    }

    fn decide(&self, asked: &DecisionRequest) -> Result<DecisionAnswer, DecisionFailure> {
        let (generation, link) = {
            let slot = self.slot();
            let link = slot
                .link
                .as_ref()
                .ok_or(DecisionFailure::Down(DownReason::NotRunning))?;
            (slot.generation, Arc::clone(link))
        };
        let answer = self.runtime.block_on(self.ask(&link, asked, ORDER_LIMIT));
        if let Some(state) = answer.as_ref().err().and_then(state_after) {
            self.settle(generation, state);
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::super::model_files::tests::{SMALL, small};
    use super::*;

    /// A Studio that takes every decision and counts them.
    async fn studio() -> (SocketAddr, Arc<Mutex<usize>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let asked = Arc::new(Mutex::new(0));
        let count = Arc::clone(&asked);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut heard = vec![0; 65_536];
                let _ = stream.read(&mut heard).await;
                *count.lock().expect("count") += 1;
                let choice = json!({"type": "choice", "choice": "B", "confidence": 0.9,
                                    "probabilities": {"A": 0.1, "B": 0.9}});
                let body = json!({
                    "model": SMALL.model,
                    "answers": {"rationale": choice, "tilt": choice, "side": choice},
                    "usage": {"input_tokens": 90, "output_tokens": 0}
                })
                .to_string();
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        (addr, asked)
    }

    fn model() -> StudioModel {
        let mut model = StudioModel::new(Handle::current()).expect("model");
        model.pin = SMALL;
        model
    }

    fn hand_over(address: &str, name: &str, folder: Option<&Path>) -> Vec<u8> {
        json!({
            "address": address, "model": name, "folder": folder,
            "created_key": {"key": "sk-unsloth-0123456789abcdef0123456789abcdef", "api_key": {
                "id": 41, "name": "FlintTrade orders", "is_active": true, "access": "inference"}}
        })
        .to_string()
        .into_bytes()
    }

    fn stands(model: &StudioModel) -> (Value, Value, Value) {
        let mut data = model.status().body["data"].take();
        let mut told = model.told();
        (
            data["files"].take(),
            told["status"].take(),
            told["reason_code"].take(),
        )
    }

    #[tokio::test]
    async fn the_pinned_files_are_checked_before_the_model_is_asked_and_at_each_order() {
        let dir = tempfile::tempdir().expect("dir");
        let folder = small(dir.path());
        let ((addr, asked), model) = (studio().await, model());
        assert_eq!(
            stands(&model),
            (Value::Null, json!("down"), json!("not_connected"))
        );
        let body = hand_over(&format!("http://{addr}"), SMALL.model, Some(&folder));
        assert_eq!(model.connect(&body).status, StatusCode::OK);
        assert_eq!(
            stands(&model),
            (json!("checking"), json!("down"), json!("not_ready"))
        );
        model.warm_up().await;
        assert_eq!(*asked.lock().expect("asked"), 1);
        assert_eq!(
            stands(&model),
            (json!("pinned"), json!("ready"), Value::Null)
        );
        let standing = model.standing().expect("connected");
        let sha256 = SMALL.weights().to_owned();
        assert_eq!(standing.digest, DigestCheck::Verified { sha256 });
        assert!(!standing.live_qualified);

        // A change takes it out of use at the next order, and putting the
        // file back does not bring it in again.
        std::fs::write(folder.join("rl_agent_config.json"), "another").expect("file");
        let standing = model.standing().expect("connected");
        assert_eq!(standing.digest, DigestCheck::Mismatch);
        small(dir.path());
        assert_eq!(
            stands(&model),
            (json!("changed"), json!("down"), json!("wrong_files"))
        );
        assert_eq!(model.connect(&body).status, StatusCode::OK);
        model.warm_up().await;
        assert_eq!(stands(&model).0, "pinned");
    }

    #[tokio::test]
    async fn a_model_with_other_files_is_never_asked() {
        let dir = tempfile::tempdir().expect("dir");
        let folder = small(dir.path());
        std::fs::write(folder.join("model.safetensors"), "WEIGHTS").expect("file");
        let ((addr, asked), model) = (studio().await, model());
        let body = hand_over(&format!("http://{addr}"), SMALL.model, Some(&folder));
        assert_eq!(model.connect(&body).status, StatusCode::OK);
        model.warm_up().await;
        model.warm_up().await;
        assert_eq!(*asked.lock().expect("asked"), 0);
        assert_eq!(
            stands(&model),
            (json!("wrong"), json!("down"), json!("wrong_files"))
        );
    }

    #[tokio::test]
    async fn only_the_pinned_model_in_a_studio_here_can_have_its_files_checked() {
        let dir = tempfile::tempdir().expect("dir");
        let folder = small(dir.path());
        let model = model();
        let here = "http://127.0.0.1:8888";
        for body in [
            hand_over("https://studio.example.com", SMALL.model, Some(&folder)),
            hand_over(here, "laya-english", Some(&folder)),
            hand_over(here, SMALL.model, Some(dir.path())),
            hand_over(here, SMALL.model, Some(Path::new(SMALL.folder))),
        ] {
            let refused = model.connect(&body);
            assert_eq!(refused.status, StatusCode::BAD_REQUEST);
            assert_eq!(refused.body["code"], "studio_folder_refused");
        }
        assert!(model.standing().is_none(), "nothing was connected");
        let body = hand_over(here, SMALL.model, None);
        assert_eq!(model.connect(&body).status, StatusCode::OK);
        let standing = model.standing().expect("connected");
        assert_eq!(standing.digest, DigestCheck::Unverifiable);
        assert_eq!(stands(&model).0, "unchecked");
    }
}
