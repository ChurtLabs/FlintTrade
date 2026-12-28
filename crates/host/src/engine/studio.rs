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
//! No answer carries the model file's digest and no Live qualification is
//! kept yet, so the model always stands as unverified: it admits Practice
//! orders and never a Live one.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_core::codes::Side;
use flinttrade_core::safety::decision_model::{DigestCheck, ModelState};
use flinttrade_engine::decision::{DecisionHost, Standing, request_for};
use flinttrade_engine::mode_switch::automation_caller;
use flinttrade_engine::session::{Session, TokenVerifier, session};
use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::CreatedKey;
use flinttrade_studio::client::{Client, Method as StudioMethod};
use flinttrade_studio::decision::{
    DecisionAnswer, DecisionFailure, DecisionRequest, DownReason, Transport, check_model_name,
    read_decision,
};
use flinttrade_studio::key::DecisionKey;
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::Notify;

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
    address: String,
    key: DecisionKey,
    model: String,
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
        let mut call = self.http.post(&request.url).timeout(limit);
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
        read_decision(asked, status, retry_after, &body)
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
        let address = slot.link.as_ref().map(|link| link.address.as_str());
        flinttrade_engine::Response::new(
            StatusCode::OK,
            json!({
                "status": "success",
                "data": {
                    "connected": slot.link.is_some(),
                    "address": address,
                    "model": model,
                    "state": state,
                },
            }),
        )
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
        self.replace(Some(Link {
            address: address.base_url(),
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
}

/// Whether `method` on `path` is this module's.
#[must_use]
pub fn serves(method: &Method, path: &str) -> bool {
    path == STUDIO_PATH && matches!(*method, Method::GET | Method::PUT | Method::DELETE)
}

impl DecisionHost for StudioModel {
    fn standing(&self) -> Option<Standing> {
        let slot = self.slot();
        slot.link.as_ref().map(|link| Standing {
            model: link.model.clone(),
            state: slot.state,
            digest: DigestCheck::Unverifiable,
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
