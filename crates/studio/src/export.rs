//! Exporting a trained checkpoint: merged 16-bit, 4-bit or compressed
//! weights, GGUF files, the LoRA adapter alone, or a whole model that is not
//! LoRA, written to a folder on Studio's computer and, with the user's own
//! Hugging Face token, pushed to a private repo.
//!
//! The main path is one call, [`Client::export_run`]: Studio loads the
//! checkpoint, makes every export asked for and frees its worker, and the
//! work goes on if the connection drops. [`Client::export_status`] with the
//! run's id reports it; the log is read with [`Client::export_logs`] or
//! streamed with [`Client::export_logs_stream`] and [`ExportLogReader`].
//! The step-by-step routes (load, each export, cleanup) are here too.
//!
//! The checkpoint's path is the real one from
//! [`Client::models_checkpoints`]: Studio refuses `ref:` handles on every
//! export route. No route sends the exported files back: on the same
//! computer they are read from the folder, from another one they go through
//! a private Hugging Face repo. Exports use the GPU and load models, so the
//! desk sends them only when the decision model may be disturbed
//! ([`crate::training::changes_loaded_models`]). A cancel always names its
//! run here: without a name Studio stops whatever export is running.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route, is_request_id, json_body};
use crate::hub::HfToken;
use crate::key::ApiKey;
use crate::sse::{MAX_FRAME_BYTES, StreamError};

/// `POST /api/export/load-checkpoint`, and the `load` of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoadCheckpoint {
    /// The checkpoint's real folder, from `GET /api/models/checkpoints`.
    pub checkpoint_path: String,
    /// Sequence length to load at (128 to 32,768; Studio's default 2048).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_seq_length: Option<u32>,
    /// 4-bit: left out, Studio picks 16-bit for a full fine-tune.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_in_4bit: Option<bool>,
    /// FlintTrade's id for this operation, so a cancel stops only it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op_id: Option<String>,
}

/// Where an export is written, and whether it is pushed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Target {
    /// A folder: relative goes under Studio's exports folder.
    pub save_directory: String,
    /// Push to Hugging Face too; needs the user's own token.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub push_to_hub: bool,
    /// The repo to push to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    /// Make the repo private.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
    /// Export only while this checkpoint is still the loaded one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_checkpoint: Option<String>,
    /// FlintTrade's id for this operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op_id: Option<String>,
}

/// How a merged model is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum MergedFormat {
    /// 16-bit, the default.
    #[serde(rename = "16-bit (FP16)")]
    Fp16,
    /// 4-bit.
    #[serde(rename = "4-bit (FP4)")]
    Fp4,
    /// FP8 for vLLM.
    #[serde(rename = "FP8 (compressed-tensors)")]
    Fp8,
    /// NVFP4 for vLLM.
    #[serde(rename = "NVFP4 (compressed-tensors)")]
    Nvfp4,
}

/// `POST /api/export/export/merged`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergedExport {
    /// Where it goes.
    #[serde(flatten)]
    pub target: Target,
    /// Its format.
    pub format_type: MergedFormat,
}

/// `POST /api/export/export/gguf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GgufExport {
    /// Where it goes.
    #[serde(flatten)]
    pub target: Target,
    /// One GGUF a quantisation (`Q4_K_M`, `Q8_0`, ...).
    pub quantization_method: Vec<String>,
}

/// `POST /api/export/export/lora`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoraExport {
    /// Where it goes.
    #[serde(flatten)]
    pub target: Target,
    /// Also a GGUF LoRA file.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gguf: bool,
}

/// `POST /api/export/run`: load, export, free, in one call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExportRunRequest {
    /// FlintTrade's id for the run, for its status and its cancel.
    pub op_id: String,
    /// The checkpoint to load.
    pub load: LoadCheckpoint,
    /// Merged exports, up to 32.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub merged: Vec<MergedExport>,
    /// GGUF files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf: Option<GgufExport>,
    /// The adapter alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lora: Option<LoraExport>,
}

/// An export route's answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ExportAnswer {
    /// Whether it worked.
    pub success: bool,
    /// What Studio says.
    pub message: String,
    /// `output_path` and others.
    #[serde(default)]
    pub details: Option<BTreeMap<String, Value>>,
}

impl ExportAnswer {
    /// Where the export was written: relative to Studio's exports folder,
    /// or absolute when outside it.
    #[must_use]
    pub fn output_path(&self) -> Option<&str> {
        self.details.as_ref()?.get("output_path")?.as_str()
    }
}

/// Where an export run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportPhase {
    /// Loading the checkpoint.
    Loading,
    /// Exporting.
    Exporting,
    /// Done, and the worker freed.
    Success,
    /// Failed.
    Error,
    /// Cancelled.
    Cancelled,
    /// A phase a newer Studio sends.
    #[serde(other)]
    Unknown,
}

impl ExportPhase {
    /// Whether the run has ended.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Success | Self::Error | Self::Cancelled)
    }
}

/// `POST /api/export/run`'s answer, and [`ExportStatus::run`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ExportRun {
    /// The run's op id.
    pub id: String,
    /// Its phase.
    pub phase: ExportPhase,
    /// Exports finished.
    #[serde(default)]
    pub steps_done: u32,
    /// Exports asked for.
    #[serde(default)]
    pub steps_total: u32,
    /// Each finished export's details, in the order asked.
    #[serde(default)]
    pub outputs: Vec<Option<BTreeMap<String, Value>>>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
}

impl ExportRun {
    /// The folders written, in the order asked.
    #[must_use]
    pub fn output_paths(&self) -> Vec<&str> {
        self.outputs
            .iter()
            .flatten()
            .filter_map(|o| o.get("output_path")?.as_str())
            .collect()
    }
}

/// `GET /api/export/status`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ExportStatus {
    /// The checkpoint loaded, if any.
    #[serde(default)]
    pub current_checkpoint: Option<String>,
    /// It is a LoRA checkpoint.
    #[serde(default)]
    pub is_peft: bool,
    /// Something is loading, exporting or freeing now.
    #[serde(default)]
    pub is_export_active: bool,
    /// What is running.
    #[serde(default)]
    pub active_op_kind: Option<String>,
    /// The last finished operation's id.
    #[serde(default)]
    pub last_op_id: Option<String>,
    /// Its outcome: `success`, `error` or `cancelled`.
    #[serde(default)]
    pub last_op_status: Option<String>,
    /// Its folder.
    #[serde(default)]
    pub last_op_output_path: Option<String>,
    /// Why it failed.
    #[serde(default)]
    pub last_op_error: Option<String>,
    /// The latest run, or the one asked for.
    #[serde(default)]
    pub run: Option<ExportRun>,
}

/// A decision model's GGUF options.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DecisionExport {
    /// `clef` or `laya`.
    pub layout: String,
    /// LoRA adapters only, merged on export.
    #[serde(default)]
    pub adapter_only: bool,
    /// False when llama.cpp cannot serve it.
    #[serde(default)]
    pub eligible: Option<bool>,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
    /// The quantisations allowed, default first.
    #[serde(default)]
    pub quantizations: Vec<String>,
    /// The default.
    pub default_quantization: String,
    /// Where the files go: the run's `gguf` folder.
    pub output_dir: String,
}

/// `GET /api/export/decision-info`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DecisionInfo {
    /// The checkpoint asked about.
    pub checkpoint_path: String,
    /// Its options, when it is a decision model.
    #[serde(default)]
    pub decision: Option<DecisionExport>,
}

/// `GET /api/export/moe-info`: null counts for a dense model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MoeInfo {
    /// The model asked about.
    pub model: String,
    /// Routed experts.
    #[serde(default)]
    pub num_experts: Option<u32>,
    /// Experts a token uses.
    #[serde(default)]
    pub top_k: Option<u32>,
}

/// `GET /api/export/llm-compressor-probe`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CompressorProbe {
    /// Compressed exports can run now.
    pub ready: bool,
    /// They need an install the user must agree to.
    pub needs_consent: bool,
    /// What the install would do.
    #[serde(default)]
    pub install_summary: Option<String>,
    /// Studio is offline.
    #[serde(default)]
    pub offline: bool,
    /// Why it cannot install.
    #[serde(default)]
    pub blocked_reason: Option<String>,
}

/// One line of the export log.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LogLine {
    /// Its number; the next read starts after it.
    #[serde(default)]
    pub seq: u64,
    /// `stdout` or `stderr`.
    #[serde(default)]
    pub stream: String,
    /// The text.
    #[serde(default)]
    pub line: String,
}

/// `GET /api/export/logs`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExportLogs {
    /// The lines after the cursor.
    #[serde(default)]
    pub entries: Vec<LogLine>,
    /// The cursor for the next read.
    pub cursor: u64,
    /// An export is running.
    #[serde(default)]
    pub active: bool,
}

#[derive(Serialize)]
struct CancelBody<'a> {
    expected_op_id: &'a str,
}

fn op_ok(id: Option<&str>) -> Result<(), BuildRefused> {
    match id {
        Some(id) if !is_request_id(id) => Err(BuildRefused::BadRequestId),
        _ => Ok(()),
    }
}

fn folder_ok(folder: &str) -> Result<(), BuildRefused> {
    let bad_step = folder.split(['/', '\\']).any(|step| step == "..");
    if folder.trim().is_empty() || bad_step || folder.chars().any(char::is_control) {
        Err(BuildRefused::BadPart)
    } else {
        Ok(())
    }
}

fn target_ok(target: &Target, token: Option<&HfToken>) -> Result<(), BuildRefused> {
    folder_ok(&target.save_directory)?;
    op_ok(target.op_id.as_deref())?;
    if target.push_to_hub
        && (token.is_none()
            || target
                .repo_id
                .as_deref()
                .is_none_or(|r| r.trim().is_empty()))
    {
        return Err(BuildRefused::BadTraining(
            "pushing needs a repo and the user's own Hugging Face token",
        ));
    }
    Ok(())
}

fn checkpoint_ok(path: &str) -> Result<(), BuildRefused> {
    if path.starts_with("ref:") {
        return Err(BuildRefused::BadTraining(
            "export needs the checkpoint's real folder, not a ref: handle",
        ));
    }
    folder_ok(path)
}

fn token_json<T: Serialize>(body: &T, token: Option<&HfToken>) -> Value {
    crate::training::with_body_token(body, token)
}

impl Client {
    /// `POST /api/export/run`. Studio answers when every export is done;
    /// the work goes on if the connection drops, so read
    /// [`Client::export_status`] with the run's id after a lost answer.
    /// The token, when given, goes with the load and every export.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key,
    /// [`BuildRefused::BadRequestId`] for an op id Studio would refuse,
    /// [`BuildRefused::BadPart`] for no export or a folder with a `..`
    /// step, and [`BuildRefused::BadTraining`] for a `ref:` checkpoint or a
    /// push without a token and a repo.
    pub fn export_run(
        &self,
        key: &ApiKey,
        run: &ExportRunRequest,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        op_ok(Some(&run.op_id))?;
        checkpoint_ok(&run.load.checkpoint_path)?;
        if run.merged.is_empty() && run.gguf.is_none() && run.lora.is_none()
            || run.merged.len() > 32
        {
            return Err(BuildRefused::BadPart);
        }
        for target in run
            .merged
            .iter()
            .map(|m| &m.target)
            .chain(run.gguf.iter().map(|g| &g.target))
            .chain(run.lora.iter().map(|l| &l.target))
        {
            target_ok(target, token)?;
        }
        let mut body = serde_json::to_value(run).unwrap_or_default();
        if let (Some(token), Some(fields)) = (token, body.as_object_mut()) {
            for (name, value) in fields.iter_mut() {
                let put = |v: &mut Value| {
                    if let Some(o) = v.as_object_mut() {
                        o.insert(
                            "hf_token".to_owned(),
                            Value::String(token.text().to_owned()),
                        );
                    }
                };
                match name.as_str() {
                    "load" | "gguf" | "lora" => put(value),
                    "merged" => value.as_array_mut().into_iter().flatten().for_each(put),
                    _ => {}
                }
            }
        }
        self.call(
            Route::ExportRun,
            Some(key),
            &[],
            Query::new(),
            json_body(&body),
        )
    }

    /// `GET /api/export/status`, with the run `op_id` when given.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn export_status(
        &self,
        key: &ApiKey,
        op_id: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        op_ok(op_id)?;
        let query = Query::new().opt("run_id", op_id);
        self.read_at(Route::ExportStatus, key, &[], query)
    }

    /// `POST /api/export/cancel` of the operation `op_id` only. Studio
    /// answers success whether or not anything was running.
    ///
    /// # Errors
    ///
    /// As [`Client::export_status`].
    pub fn export_cancel(&self, key: &ApiKey, op_id: &str) -> Result<Request, BuildRefused> {
        op_ok(Some(op_id))?;
        self.send_json(
            Route::ExportCancel,
            key,
            &[],
            &CancelBody {
                expected_op_id: op_id,
            },
        )
    }

    /// `POST /api/export/cleanup`: stop the export worker and free its
    /// memory.
    ///
    /// # Errors
    ///
    /// As [`Client::export_status`].
    pub fn export_cleanup(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(Route::ExportCleanup, Some(key), &[], Query::new(), None)
    }

    /// `POST /api/export/load-checkpoint`.
    ///
    /// # Errors
    ///
    /// As [`Client::export_run`].
    pub fn export_load(
        &self,
        key: &ApiKey,
        load: &LoadCheckpoint,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        checkpoint_ok(&load.checkpoint_path)?;
        op_ok(load.op_id.as_deref())?;
        self.call(
            Route::ExportLoad,
            Some(key),
            &[],
            Query::new(),
            json_body(&token_json(load, token)),
        )
    }

    /// `POST /api/export/export/merged`, of the loaded checkpoint.
    ///
    /// # Errors
    ///
    /// As [`Client::export_run`].
    pub fn export_merged(
        &self,
        key: &ApiKey,
        export: &MergedExport,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        target_ok(&export.target, token)?;
        let body = json_body(&token_json(export, token));
        self.call(Route::ExportMerged, Some(key), &[], Query::new(), body)
    }

    /// `POST /api/export/export/base`: save a loaded model that is not
    /// LoRA.
    ///
    /// # Errors
    ///
    /// As [`Client::export_run`].
    pub fn export_base(
        &self,
        key: &ApiKey,
        target: &Target,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        target_ok(target, token)?;
        let body = json_body(&token_json(target, token));
        self.call(Route::ExportBase, Some(key), &[], Query::new(), body)
    }

    /// `POST /api/export/export/gguf`.
    ///
    /// # Errors
    ///
    /// As [`Client::export_run`], and [`BuildRefused::BadPart`] for no
    /// quantisation.
    pub fn export_gguf(
        &self,
        key: &ApiKey,
        export: &GgufExport,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        target_ok(&export.target, token)?;
        if export.quantization_method.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = json_body(&token_json(export, token));
        self.call(Route::ExportGguf, Some(key), &[], Query::new(), body)
    }

    /// `POST /api/export/export/lora`.
    ///
    /// # Errors
    ///
    /// As [`Client::export_run`].
    pub fn export_lora(
        &self,
        key: &ApiKey,
        export: &LoraExport,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        target_ok(&export.target, token)?;
        let body = json_body(&token_json(export, token));
        self.call(Route::ExportLora, Some(key), &[], Query::new(), body)
    }

    /// `GET /api/export/decision-info` of a checkpoint folder.
    ///
    /// # Errors
    ///
    /// As [`Client::export_run`], for a `ref:` handle or a `..` step.
    pub fn export_decision_info(
        &self,
        key: &ApiKey,
        checkpoint: &str,
    ) -> Result<Request, BuildRefused> {
        checkpoint_ok(checkpoint)?;
        let query = Query::new().text("checkpoint_path", checkpoint);
        self.read_at(Route::ExportDecisionInfo, key, &[], query)
    }

    /// `GET /api/export/moe-info` of a folder or Hub id; a gated repo's
    /// token goes in `X-HF-Token` with
    /// [`crate::client::Request::with_hf_token`].
    ///
    /// # Errors
    ///
    /// As [`Client::export_status`], and [`BuildRefused::BadPart`] for an
    /// empty name.
    pub fn export_moe_info(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        let query = Query::new().text("model", model);
        self.read_at(Route::ExportMoeInfo, key, &[], query)
    }

    /// `GET /api/export/llm-compressor-probe`.
    ///
    /// # Errors
    ///
    /// As [`Client::export_status`].
    pub fn export_compressor_probe(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ExportCompressorProbe, key, &[], Query::new())
    }

    /// `GET /api/export/logs` after `since`; from the run's start when
    /// `None`.
    ///
    /// # Errors
    ///
    /// As [`Client::export_status`].
    pub fn export_logs(&self, key: &ApiKey, since: Option<u64>) -> Result<Request, BuildRefused> {
        let query = Query::new().num("since", since);
        self.read_at(Route::ExportLogs, key, &[], query)
    }

    /// `POST /api/export/logs/stream` after `since`, read with
    /// [`ExportLogReader`].
    ///
    /// # Errors
    ///
    /// As [`Client::export_status`].
    pub fn export_logs_stream(
        &self,
        key: &ApiKey,
        since: Option<u64>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().num("since", since);
        Ok(self
            .call(Route::ExportLogsStream, Some(key), &[], query, None)?
            .accepting("text/event-stream"))
    }
}

/// One event of the export log stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportLogEvent {
    /// A line.
    Line(LogLine),
    /// Nothing new, still running.
    Heartbeat,
    /// The worker is idle: the stream ends.
    Complete,
    /// The stream failed on Studio's side.
    Failed(String),
    /// The export belongs to another account.
    Busy,
}

#[derive(Deserialize)]
struct ErrorFrame {
    #[serde(default)]
    error: String,
}

/// Reads the export log stream piece by piece: `retry`, then `log`
/// frames whose id is the line's number, `heartbeat`, and `complete`,
/// `error` or `busy` at the end.
#[derive(Debug, Default)]
pub struct ExportLogReader {
    line: Vec<u8>,
    data: String,
    has_data: bool,
    event: String,
    id: Option<u64>,
    last_seq: Option<u64>,
    done: bool,
}

impl ExportLogReader {
    /// A reader at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether an event that ends the stream has been read.
    #[must_use]
    pub const fn is_done(&self) -> bool {
        self.done
    }

    /// The last line's number, for `since` when asking again.
    #[must_use]
    pub const fn last_seq(&self) -> Option<u64> {
        self.last_seq
    }

    /// Takes the next bytes and returns the events they complete.
    ///
    /// # Errors
    ///
    /// [`StreamError`] at the first frame that cannot be read.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<ExportLogEvent>, StreamError> {
        let mut events = Vec::new();
        for &byte in bytes {
            if byte != b'\n' {
                self.line.push(byte);
                if self.line.len() + self.data.len() > MAX_FRAME_BYTES {
                    return Err(StreamError::FrameTooLong);
                }
                continue;
            }
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            let line = std::mem::take(&mut self.line);
            if line.is_empty() {
                if let Some(event) = self.end_frame()? {
                    events.push(event);
                }
                continue;
            }
            if self.done {
                return Err(StreamError::AfterDone);
            }
            let line = std::str::from_utf8(&line).map_err(|_| StreamError::NotText)?;
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "data" => {
                    if self.has_data {
                        self.data.push('\n');
                    }
                    self.data.push_str(value);
                    self.has_data = true;
                }
                "event" => value.clone_into(&mut self.event),
                "id" => self.id = value.parse().ok(),
                _ => {}
            }
        }
        Ok(events)
    }

    fn end_frame(&mut self) -> Result<Option<ExportLogEvent>, StreamError> {
        let event = std::mem::take(&mut self.event);
        let id = self.id.take();
        if !std::mem::take(&mut self.has_data) {
            return Ok(None);
        }
        let data = std::mem::take(&mut self.data);
        if self.done {
            return Err(StreamError::AfterDone);
        }
        let unreadable = || StreamError::Unreadable(data.chars().take(120).collect());
        let read = match event.as_str() {
            "log" => {
                let mut line: LogLine = serde_json::from_str(&data).map_err(|_| unreadable())?;
                if let Some(id) = id {
                    line.seq = id;
                    self.last_seq = Some(id);
                }
                ExportLogEvent::Line(line)
            }
            "heartbeat" => ExportLogEvent::Heartbeat,
            "complete" => ExportLogEvent::Complete,
            "error" => {
                let frame: ErrorFrame = serde_json::from_str(&data).map_err(|_| unreadable())?;
                ExportLogEvent::Failed(frame.error)
            }
            "busy" => ExportLogEvent::Busy,
            _ => return Ok(None),
        };
        if matches!(
            read,
            ExportLogEvent::Complete | ExportLogEvent::Failed(_) | ExportLogEvent::Busy
        ) {
            self.done = true;
        }
        Ok(Some(read))
    }
}

/// One checkpoint of a run, from `GET /api/models/checkpoints`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CheckpointInfo {
    /// The folder's name, such as `checkpoint-60`, or the run's own.
    pub display_name: String,
    /// Its real folder on Studio's computer, which export takes. Never
    /// log it.
    pub path: String,
    /// The loss at that checkpoint.
    #[serde(default)]
    pub loss: Option<f64>,
}

/// A run's folder and its checkpoints.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RunCheckpoints {
    /// The run's folder name: what `fine_tuned_model` and a load name.
    pub name: String,
    /// The final checkpoint and the ones saved on the way.
    #[serde(default)]
    pub checkpoints: Vec<CheckpointInfo>,
    /// The base model.
    #[serde(default)]
    pub base_model: Option<String>,
    /// `LORA` for an adapter run, none for a full fine-tune.
    #[serde(default)]
    pub peft_type: Option<String>,
    /// The LoRA rank.
    #[serde(default)]
    pub lora_rank: Option<u32>,
}

/// `GET /api/models/checkpoints`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CheckpointList {
    /// The folder scanned.
    #[serde(default)]
    pub outputs_dir: String,
    /// Every run found, with its checkpoints.
    #[serde(default)]
    pub models: Vec<RunCheckpoints>,
}

impl CheckpointList {
    /// The run whose folder is `name`.
    #[must_use]
    pub fn run(&self, name: &str) -> Option<&RunCheckpoints> {
        self.models.iter().find(|m| m.name == name)
    }
}
