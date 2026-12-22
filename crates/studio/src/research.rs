//! Deep research (`/api/chat/research-runs`): Studio plans a set of
//! searches for a saved chat message, waits for the plan to be approved,
//! then searches the web and the chat's documents and writes a report.
//!
//! A run searches from Studio's computer, outside FlintTrade, so Studio
//! refuses it (403) when its own tool setting is off, and a key may not run
//! one through a Claude Agent connection. FlintTrade never approves a plan
//! by itself: [`Client::research_approve`] takes the plan's revision and
//! hash as the user saw them, and Studio refuses a plan changed since.
//! Every route goes with the user's full key.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;

/// The most steps a plan may have.
pub const MAX_PLAN_STEPS: usize = 30;

/// An MCP tool a run may use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSource {
    /// The server's id in Studio.
    pub server_id: String,
    /// The tool.
    pub tool: String,
}

/// `POST /api/chat/research-runs`. Studio takes no other field.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRequest {
    /// The saved chat.
    pub thread_id: String,
    /// The user message to research; it must have text, or `question`.
    pub user_message_id: String,
    /// The answer message the report goes into.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assistant_message_id: Option<String>,
    /// The model and its settings, as a chat request names them.
    pub inference_request: serde_json::Map<String, Value>,
    /// Which documents to search: `{"type": "kb", "kbId": ...}` and the
    /// like.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rag_scope: Option<Value>,
    /// MCP tools it may use (20 at most).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mcp_sources: Vec<McpSource>,
    /// Limits: `maxSteps`, `modelTimeoutSeconds` and the like.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budgets: Option<BTreeMap<String, i64>>,
    /// Sites to keep to or keep away from: `allow` and `block` lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website_policy: Option<BTreeMap<String, Vec<String>>>,
    /// Extra instructions (32,000 characters at most).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// The question, when the message itself has no text (2000 at most).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
}

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    /// Its title (1 to 200 characters).
    pub title: String,
    /// What it searches (1 to 500 characters).
    pub query: String,
}

/// A plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Its title (1 to 200 characters).
    pub title: String,
    /// Its steps (1 to [`MAX_PLAN_STEPS`]).
    pub steps: Vec<PlanStep>,
}

impl Plan {
    fn refusal(&self) -> Option<&'static str> {
        let short = |s: &str, max: usize| !s.trim().is_empty() && s.chars().count() <= max;
        if !short(&self.title, 200) {
            return Some("a plan's title of 1 to 200 characters");
        }
        if self.steps.is_empty() || self.steps.len() > MAX_PLAN_STEPS {
            return Some("a plan of 1 to 30 steps");
        }
        if self
            .steps
            .iter()
            .any(|s| !short(&s.title, 200) || !short(&s.query, 500))
        {
            return Some("each step a title of 1 to 200 characters and a search of 1 to 500");
        }
        None
    }
}

/// A run's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Writing its plan.
    Planning,
    /// Waiting for the plan to be approved.
    AwaitingApproval,
    /// Approved, waiting to run.
    Queued,
    /// Searching.
    Running,
    /// Paused.
    Paused,
    /// Stopping.
    Cancelling,
    /// Stopped.
    Cancelled,
    /// Done.
    Completed,
    /// Failed.
    Failed,
    /// A state a newer Studio sends.
    #[serde(other)]
    Unknown,
}

impl RunState {
    /// Whether the run has ended.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Cancelled | Self::Completed | Self::Failed)
    }
}

/// One step as it ran.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStep {
    /// Its place.
    pub position: u32,
    /// Its title.
    pub title: String,
    /// What it searched.
    pub query: String,
    /// Its state.
    #[serde(default)]
    pub status: Option<String>,
    /// What it found, as Studio keeps it.
    #[serde(default)]
    pub result: Option<Value>,
}

/// A web page a run read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSource {
    /// The step that read it.
    #[serde(default)]
    pub step_position: Option<u32>,
    /// Its address.
    pub url: String,
    /// Its title.
    #[serde(default)]
    pub title: Option<String>,
    /// The part used.
    #[serde(default)]
    pub snippet: Option<String>,
}

/// A document chunk a run used.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSource {
    /// The document.
    pub document_id: String,
    /// Its name.
    #[serde(default)]
    pub filename: Option<String>,
    /// Its page.
    #[serde(default)]
    pub page: Option<u64>,
    /// The score.
    #[serde(default)]
    pub score: Option<f64>,
    /// The part used.
    #[serde(default)]
    pub snippet: Option<String>,
}

/// A research run.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRun {
    /// Its id.
    pub id: String,
    /// The chat.
    pub thread_id: String,
    /// The message researched.
    pub user_message_id: String,
    /// The answer message.
    #[serde(default)]
    pub assistant_message_id: Option<String>,
    /// Its state.
    pub status: RunState,
    /// The plan, once written.
    #[serde(default)]
    pub plan: Option<Plan>,
    /// The plan's revision: send it back to edit or approve.
    #[serde(default)]
    pub plan_revision: u64,
    /// The plan's hash: send it back to approve.
    #[serde(default)]
    pub plan_hash: Option<String>,
    /// Tries after the first.
    #[serde(default)]
    pub retry_count: u64,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The report.
    #[serde(default)]
    pub report: Option<String>,
    /// The last event's number.
    #[serde(default)]
    pub last_event_seq: u64,
    /// Steps as they ran (one run's read only).
    #[serde(default)]
    pub steps: Vec<RunStep>,
    /// Web pages read.
    #[serde(default)]
    pub sources: Vec<WebSource>,
    /// Document chunks used.
    #[serde(default)]
    pub document_sources: Vec<DocumentSource>,
}

/// `GET /api/chat/research-runs/active`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveRuns {
    /// The chat's active runs.
    pub runs: Vec<ResearchRun>,
    /// The chat already had a run.
    #[serde(default)]
    pub has_run: bool,
}

/// One event of a run's stream (`event:` is its kind; `id:` its number).
/// Most carry the run as it is after the event.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchEvent {
    /// The run after it, for events that carry it.
    #[serde(default)]
    pub run: Option<ResearchRun>,
    /// When.
    #[serde(default)]
    pub created_at: Option<Value>,
    /// The rest, as sent.
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

/// `POST /api/chat/research-runs/{id}/retry`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetryRequest {
    /// New limits; only `modelTimeoutSeconds` is taken.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budgets: Option<BTreeMap<String, i64>>,
    /// New site lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website_policy: Option<BTreeMap<String, Vec<String>>>,
    /// Another model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inference_request: Option<serde_json::Map<String, Value>>,
}

impl Client {
    /// `POST /api/chat/research-runs`: 202 with the run, which then plans.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::BadData`] for missing ids, more than 20 MCP tools, or
    /// instructions or a question longer than Studio takes.
    pub fn research_create(
        &self,
        key: &ApiKey,
        request: &ResearchRequest,
    ) -> Result<Request, BuildRefused> {
        if request.thread_id.is_empty() || request.user_message_id.is_empty() {
            return Err(BuildRefused::BadData("a run names its chat and message"));
        }
        if request.mcp_sources.len() > 20
            || request
                .instructions
                .as_deref()
                .is_some_and(|i| i.chars().count() > 32_000)
            || request
                .question
                .as_deref()
                .is_some_and(|q| q.chars().count() > 2000)
        {
            return Err(BuildRefused::BadData("more than Studio takes for a run"));
        }
        self.send_json(Route::ResearchCreate, key, &[], request)
    }

    /// `GET /api/chat/research-runs/active?threadId=`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::BadPart`] for an empty chat id.
    pub fn research_active(&self, key: &ApiKey, thread: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ResearchActive,
            key,
            &[],
            Query::new().text("threadId", thread),
        )
    }

    /// `GET /api/chat/research-runs/{run_id}`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::BadPart`] for an id that cannot be a path part.
    pub fn research_run(&self, key: &ApiKey, run: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::ResearchRun, key, &[("run_id", run)], Query::new())
    }

    /// `PUT /api/chat/research-runs/{run_id}/plan`: 409 when the plan was
    /// changed since `revision`.
    ///
    /// # Errors
    ///
    /// As [`Client::research_run`], and [`BuildRefused::BadData`] for a plan
    /// Studio refuses.
    pub fn research_plan(
        &self,
        key: &ApiKey,
        run: &str,
        plan: &Plan,
        revision: u64,
    ) -> Result<Request, BuildRefused> {
        if let Some(why) = plan.refusal() {
            return Err(BuildRefused::BadData(why));
        }
        let body = serde_json::json!({ "plan": plan, "expectedRevision": revision });
        self.send_json(Route::ResearchPlan, key, &[("run_id", run)], &body)
    }

    /// `POST /api/chat/research-runs/{run_id}/approve`: start the searches
    /// of the plan the user saw, named by its revision and hash.
    ///
    /// # Errors
    ///
    /// As [`Client::research_run`], and [`BuildRefused::BadData`] for a
    /// revision of 0 or a hash that is not 64 characters.
    pub fn research_approve(
        &self,
        key: &ApiKey,
        run: &str,
        revision: u64,
        hash: &str,
    ) -> Result<Request, BuildRefused> {
        if revision == 0 || hash.chars().count() != 64 {
            return Err(BuildRefused::BadData(
                "the plan's revision and its 64-character hash",
            ));
        }
        let body = serde_json::json!({ "planRevision": revision, "planHash": hash });
        self.send_json(Route::ResearchApprove, key, &[("run_id", run)], &body)
    }

    /// `POST /api/chat/research-runs/{run_id}/cancel?expected_attempt=`:
    /// stop it; with `attempt`, only while that try is the one running.
    ///
    /// # Errors
    ///
    /// As [`Client::research_run`].
    pub fn research_cancel(
        &self,
        key: &ApiKey,
        run: &str,
        attempt: Option<u64>,
    ) -> Result<Request, BuildRefused> {
        self.call(
            Route::ResearchCancel,
            Some(key),
            &[("run_id", run)],
            Query::new().num("expected_attempt", attempt),
            None,
        )
    }

    /// `POST /api/chat/research-runs/{run_id}/retry`.
    ///
    /// # Errors
    ///
    /// As [`Client::research_run`].
    pub fn research_retry(
        &self,
        key: &ApiKey,
        run: &str,
        retry: &RetryRequest,
    ) -> Result<Request, BuildRefused> {
        self.send_json(Route::ResearchRetry, key, &[("run_id", run)], retry)
    }

    /// `POST /api/chat/research-runs/{run_id}/events?after=`: the run's
    /// events from after `after`; read them with
    /// [`crate::wire::FrameReader`] and [`ResearchEvent`].
    ///
    /// # Errors
    ///
    /// As [`Client::research_run`].
    pub fn research_events(
        &self,
        key: &ApiKey,
        run: &str,
        after: Option<u64>,
    ) -> Result<Request, BuildRefused> {
        Ok(self
            .call(
                Route::ResearchEvents,
                Some(key),
                &[("run_id", run)],
                Query::new().num("after", after),
                None,
            )?
            .accepting("text/event-stream"))
    }
}
