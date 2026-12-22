//! Speech and audio (`/api/inference/audio`, `/api/whisper`,
//! `/api/youtube`): speech to text with its saved transcripts, text to
//! speech, audio runs (clone, edit, convert, music, separate), uploaded
//! audio, saved voices and the clips Studio keeps.
//!
//! The one trading use is dictated journal notes: send the recording with
//! [`Client::transcribe_raw`] and read back the text. Studio's speech
//! engines run beside the chat model without evicting it; with
//! [`Device::Cpu`] they keep off the graphics card altogether, so the
//! decision model keeps it.
//!
//! Every route goes with the user's full key, never the order path's
//! inference-only key. A clip plays through a link `signed-url` makes
//! ([`Client::audio_clip_file_signed`]), which takes no key and whose token
//! is never printed. FlintTrade never sends audio to a saved outside
//! connection, so the requests here have no `provider_id` and no
//! credential fields; Studio's `/v1/audio/*` paths are the same handlers
//! as these and are not built twice.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{ChatRequest, LoadRequest};
use crate::client::{AnswerError, BuildRefused, Client, Query, Request, Route, without_tools};
use crate::hub::HfToken;
use crate::key::ApiKey;
use crate::wire::{Form, SignedLink};

/// The largest recording Studio transcribes: 25 MB.
pub const RAW_AUDIO_LIMIT: usize = 25 * 1024 * 1024;

/// Where a speech model is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// Studio picks.
    Auto,
    /// The processor: the graphics card stays with the decision model.
    Cpu,
    /// The graphics card.
    Gpu,
}

impl Device {
    /// As Studio writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
        }
    }
}

/// A speech-to-text engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SttEngine {
    /// Transformers Whisper, Studio's default.
    Transformers,
    /// whisper.cpp.
    Gguf,
    /// llama.cpp's speech models, such as Qwen3-ASR.
    Mtmd,
    /// audio.cpp.
    Audiocpp,
}

impl SttEngine {
    /// As Studio writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transformers => "transformers",
            Self::Gguf => "gguf",
            Self::Mtmd => "mtmd",
            Self::Audiocpp => "audiocpp",
        }
    }
}

/// A speech-to-text model to download, load or check. Every field may be
/// left for Studio's default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SttModel {
    /// The model's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The engine.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<SttEngine>,
    /// Where to hold it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    /// An audio.cpp model's variant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_variant: Option<String>,
    /// llama.cpp only: 0 sizes the context for the recording, or a multiple
    /// of 256 from 1024 to 65536.
    #[serde(skip_serializing_if = "is_zero")]
    pub context_length: u32,
    /// The download to cancel, as the download's answer named it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl SttModel {
    /// `model` on the processor, with its engine's default otherwise.
    #[must_use]
    pub fn on_processor(model: &str) -> Self {
        Self {
            model: Some(model.to_owned()),
            device: Some(Device::Cpu),
            ..Self::default()
        }
    }
}

/// Studio's rule for a speech context: 0, or a multiple of 256 from 1024
/// to 65536.
#[must_use]
pub const fn context_length_ok(length: u32) -> bool {
    length == 0 || (length >= 1024 && length <= 65536 && length.is_multiple_of(256))
}

/// One engine's part of [`SttStatus`].
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SttEngineStatus {
    /// It can run here.
    #[serde(default)]
    pub available: bool,
    /// The model in memory.
    #[serde(default)]
    pub loaded_model: Option<String>,
    /// An audio.cpp model's variant in memory.
    #[serde(default)]
    pub loaded_variant: Option<String>,
    /// A load is under way.
    #[serde(default)]
    pub loading: bool,
    /// Where it is held.
    #[serde(default)]
    pub device: Option<String>,
    /// Seconds an idle model stays loaded.
    #[serde(default)]
    pub keep_alive_seconds: Option<f64>,
    /// The engine's default model.
    #[serde(default)]
    pub default_model: Option<String>,
    /// The models it offers.
    #[serde(default)]
    pub models: Vec<String>,
    /// Those on Studio's computer.
    #[serde(default)]
    pub downloaded_models: Vec<String>,
    /// A download's progress, as sent.
    #[serde(default)]
    pub download: Option<Value>,
}

/// `GET /api/inference/audio/stt/status`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SttStatus {
    /// Transformers Whisper can run.
    #[serde(default)]
    pub available: bool,
    /// Transformers' model in memory.
    #[serde(default)]
    pub loaded_model: Option<String>,
    /// Studio's default model.
    #[serde(default)]
    pub default_model: Option<String>,
    /// Transformers Whisper.
    #[serde(default)]
    pub transformers: Option<SttEngineStatus>,
    /// llama.cpp.
    #[serde(default)]
    pub mtmd: Option<SttEngineStatus>,
    /// whisper.cpp.
    #[serde(default)]
    pub gguf: Option<SttEngineStatus>,
    /// audio.cpp.
    #[serde(default)]
    pub audiocpp: Option<SttEngineStatus>,
}

impl SttStatus {
    /// Each engine Studio reported, by name.
    pub fn engines(&self) -> impl Iterator<Item = (SttEngine, &SttEngineStatus)> {
        [
            (SttEngine::Transformers, self.transformers.as_ref()),
            (SttEngine::Gguf, self.gguf.as_ref()),
            (SttEngine::Mtmd, self.mtmd.as_ref()),
            (SttEngine::Audiocpp, self.audiocpp.as_ref()),
        ]
        .into_iter()
        .filter_map(|(engine, status)| status.map(|s| (engine, s)))
    }

    /// The engine and model in memory, if any.
    #[must_use]
    pub fn loaded(&self) -> Option<(SttEngine, &str)> {
        self.engines()
            .find_map(|(engine, s)| s.loaded_model.as_deref().map(|m| (engine, m)))
    }

    /// Every model on Studio's computer, with its engine.
    #[must_use]
    pub fn downloaded(&self) -> Vec<(SttEngine, String)> {
        self.engines()
            .flat_map(|(engine, s)| s.downloaded_models.iter().map(move |m| (engine, m.clone())))
            .collect()
    }
}

/// `GET /api/inference/audio/stt/capabilities`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SttCapabilities {
    /// The engine that would run it.
    #[serde(default)]
    pub engine: Option<String>,
    /// Its family.
    #[serde(default)]
    pub family: Option<String>,
    /// `on_request`, `always` or `unsupported`.
    pub timestamps: String,
    /// It tells speakers apart.
    #[serde(default)]
    pub speakers: bool,
    /// It takes an accent hint.
    #[serde(default)]
    pub accent_hint: bool,
    /// It runs on the processor only.
    #[serde(default)]
    pub cpu_only: bool,
    /// The longest recording it takes.
    #[serde(default)]
    pub max_seconds: Option<f64>,
}

/// `POST /api/inference/audio/stt/load` and `/unload`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SttLoaded {
    /// The model in memory now.
    #[serde(default)]
    pub loaded_model: Option<String>,
    /// Where.
    #[serde(default)]
    pub device: Option<String>,
    /// An unload freed what was held.
    #[serde(default)]
    pub released: Option<bool>,
}

/// `POST /api/inference/audio/stt/download` and its cancel: the download's
/// progress.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SttDownload {
    /// The download's id, to cancel it.
    #[serde(default)]
    pub download_id: Option<String>,
    /// The cancel stopped one.
    #[serde(default)]
    pub cancelled: Option<bool>,
    /// The rest of Studio's progress, as sent.
    #[serde(flatten)]
    pub progress: BTreeMap<String, Value>,
}

/// `POST /api/inference/audio/stt/validate`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SttValidated {
    /// The model's id.
    pub model: String,
    /// Its Hub repo.
    pub repo: String,
    /// The commit checked.
    #[serde(default)]
    pub revision: Option<String>,
}

/// How a transcription is asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscribeOptions {
    /// The model; Studio's default when absent.
    pub model: Option<String>,
    /// The engine.
    pub engine: Option<SttEngine>,
    /// Where to hold the model when the call loads it.
    pub device: Option<Device>,
    /// A BCP-47 language, or detect it.
    pub language: Option<String>,
    /// Quick single-candidate decoding, for dictation.
    pub fast: bool,
    /// llama.cpp's context, as [`SttModel::context_length`].
    pub context_length: u32,
    /// Segment timestamps where the model has them.
    pub timestamps: bool,
}

impl TranscribeOptions {
    /// A dictated note: `model` on the processor, decoded fast.
    #[must_use]
    pub fn dictation(model: &str) -> Self {
        Self {
            model: Some(model.to_owned()),
            device: Some(Device::Cpu),
            fast: true,
            ..Self::default()
        }
    }
}

/// A transcription.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Transcription {
    /// The text.
    pub text: String,
    /// The model that wrote it.
    pub model: String,
    /// The language heard.
    #[serde(default)]
    pub language: Option<String>,
    /// The recording's length in seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    /// Timed segments, as sent.
    #[serde(default)]
    pub segments: Vec<Value>,
    /// Who spoke, as sent.
    #[serde(default)]
    pub speakers: Option<Value>,
}

/// One line of a streamed transcription.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TranscriptEvent {
    /// Progress: text so far and the phase (loading, decoding).
    Progress {
        /// Text so far.
        #[serde(default)]
        text: String,
        /// The phase.
        #[serde(default)]
        phase: Option<String>,
    },
    /// Still working.
    Heartbeat,
    /// The whole transcription, and the transcript Studio saved.
    Complete {
        /// The text.
        #[serde(default)]
        text: String,
        /// The model.
        #[serde(default)]
        model: Option<String>,
        /// The language heard.
        #[serde(default)]
        language: Option<String>,
        /// The saved transcript, when the text was not empty.
        #[serde(default)]
        record: Option<TranscriptRow>,
    },
    /// It failed.
    Error {
        /// Studio's message.
        #[serde(default)]
        message: Value,
    },
    /// A line kind this client does not know.
    #[serde(other)]
    Unknown,
}

/// Reads JSON lines (`application/x-ndjson`) in any pieces.
#[derive(Debug, Default)]
pub struct LineReader {
    line: Vec<u8>,
}

impl LineReader {
    /// A reader at the start.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the next bytes and returns the lines they complete.
    ///
    /// # Errors
    ///
    /// [`AnswerError::Unreadable`] for a line that is not an event or is
    /// longer than 16 MiB.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<TranscriptEvent>, AnswerError> {
        let mut out = Vec::new();
        for &byte in bytes {
            if byte != b'\n' {
                if self.line.len() >= 16 * 1024 * 1024 {
                    return Err(AnswerError::Unreadable("a line is too long".to_owned()));
                }
                self.line.push(byte);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            out.push(
                serde_json::from_slice(&line)
                    .map_err(|e| AnswerError::Unreadable(e.to_string()))?,
            );
        }
        Ok(out)
    }
}

/// A saved transcript as lists show it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TranscriptRow {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: String,
    /// The text.
    pub text: String,
    /// The model that wrote it.
    pub model: String,
    /// Made, ISO 8601.
    pub created_at: String,
    /// Seconds of audio.
    #[serde(default)]
    pub duration: Option<f64>,
    /// The language.
    #[serde(default)]
    pub language: Option<String>,
    /// Archived.
    #[serde(default)]
    pub archived: bool,
    /// How many timed segments.
    #[serde(default)]
    pub segment_count: Option<u32>,
    /// It has word timings.
    #[serde(default)]
    pub has_words: Option<bool>,
}

/// `GET /api/inference/audio/transcripts`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TranscriptPage {
    /// Newest first.
    pub transcripts: Vec<TranscriptRow>,
    /// Pass as `before` for the next page.
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// `GET /api/inference/audio/transcripts/{transcript_id}`: with segments,
/// words and speakers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Transcript {
    /// The row.
    #[serde(flatten)]
    pub row: TranscriptRow,
    /// Timed segments, as sent.
    #[serde(default)]
    pub segments: Vec<Value>,
    /// Word timings, as sent.
    #[serde(default)]
    pub words: Vec<Value>,
    /// Speaker names by id.
    #[serde(default)]
    pub speaker_names: BTreeMap<String, Option<String>>,
}

/// `{"removed": n}` from a clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Removed {
    /// How many went.
    pub removed: u64,
}

/// `{"deleted": true}` or `{"removed": true}` from a delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Gone {
    /// It went.
    #[serde(default, alias = "removed")]
    pub deleted: bool,
}

/// A clip Studio kept.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AudioClip {
    /// Its id.
    pub id: String,
    /// Its file, under Studio's address, with a key.
    pub url: String,
    /// The text it speaks, or the run's prompt.
    pub prompt: String,
    /// The model.
    pub model: String,
    /// `tts`, `music` and the like.
    pub audio_type: String,
    /// Samples a second.
    pub sample_rate: u32,
    /// Seconds.
    pub duration_s: f64,
    /// Made, ISO 8601.
    pub created_at: String,
    /// Pinned to the top.
    #[serde(default)]
    pub pinned: bool,
    /// Archived.
    #[serde(default)]
    pub archived: bool,
    /// The run's workflow.
    #[serde(default)]
    pub workflow: Option<String>,
    /// Clips of one run share it.
    #[serde(default)]
    pub group_id: Option<String>,
    /// Its source upload is kept.
    #[serde(default)]
    pub source_saved: bool,
}

/// `GET /api/inference/audio/gallery`: pinned first, then newest.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AudioPage {
    /// The clips.
    pub audio: Vec<AudioClip>,
    /// More follow.
    #[serde(default)]
    pub has_more: bool,
    /// The next page's cursor.
    #[serde(default)]
    pub next_before_mtime: Option<f64>,
    /// The next page's cursor.
    #[serde(default)]
    pub next_before_id: Option<String>,
    /// The next page's cursor.
    #[serde(default)]
    pub next_before_pin: Option<f64>,
}

impl AudioPage {
    /// The cursor for the next page, when there is one.
    #[must_use]
    pub fn next(&self) -> Option<AudioCursor> {
        match (&self.next_before_mtime, &self.next_before_id) {
            (Some(mtime), Some(id)) if self.has_more => Some(AudioCursor {
                mtime: *mtime,
                id: id.clone(),
                pin: self.next_before_pin,
            }),
            _ => None,
        }
    }
}

/// Where the next page of clips starts.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioCursor {
    /// The last clip's order key.
    pub mtime: f64,
    /// The last clip's id.
    pub id: String,
    /// The last clip's pin rank.
    pub pin: Option<f64>,
}

/// A clip's workflow, to clear only its clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Workflow {
    /// Text to speech.
    Speak,
    /// Speech in a cloned voice.
    Clone,
    /// Edited speech.
    Edit,
    /// Voice conversion.
    Convert,
    /// Music or sound.
    Music,
    /// Stems or speakers pulled apart.
    Separate,
}

impl Workflow {
    /// As Studio writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Speak => "speak",
            Self::Clone => "clone",
            Self::Edit => "edit",
            Self::Convert => "convert",
            Self::Music => "music",
            Self::Separate => "separate",
        }
    }
}

/// A gallery item's pin and archive marks: only those set change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Flags {
    /// Pin or unpin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    /// Archive or restore.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

/// A gallery item copied into a chat project's folder.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProjectCopy {
    /// Where, inside the project.
    pub path: String,
    /// The project already had it.
    #[serde(default)]
    pub already: bool,
}

/// A link Studio signed for one gallery file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SignedUrl {
    /// The signed path; take it with [`SignedUrl::link`].
    pub url: String,
}

impl SignedUrl {
    /// The link, if it is one to `file-signed` under `prefix`.
    #[must_use]
    pub fn link(&self, prefix: &str) -> Option<SignedLink> {
        SignedLink::new(&self.url, prefix).filter(|link| link.path().ends_with("/file-signed"))
    }
}

/// Audio named by id: an upload, a kept clip or a saved voice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSource {
    /// An upload from [`Client::audio_input_upload`].
    Input(String),
    /// A kept clip.
    Clip(String),
    /// A saved voice.
    Voice(String),
}

impl AudioSource {
    fn field(&self) -> (&'static str, &str) {
        match self {
            Self::Input(id) => ("input_id", id),
            Self::Clip(id) => ("clip_id", id),
            Self::Voice(id) => ("voice_id", id),
        }
    }

    fn json(&self) -> Value {
        let (name, id) = self.field();
        serde_json::json!({ name: id })
    }

    fn check(&self) -> Result<(), BuildRefused> {
        audio_id(self.field().1)
    }
}

impl Serialize for AudioSource {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.json().serialize(s)
    }
}

/// An id Studio takes for audio: letters, digits, `_` and `-`, 1 to 128.
fn audio_id(id: &str) -> Result<(), BuildRefused> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(BuildRefused::BadPart)
    }
}

/// An uploaded recording.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AudioInput {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Seconds.
    pub duration_s: f64,
    /// Samples a second.
    pub sample_rate: u32,
    /// Channels.
    pub channels: u32,
    /// Its file, with a key.
    pub url: String,
    /// When Studio forgets it, ISO 8601.
    pub expires_at: String,
}

/// What an input's transcription is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InputPurpose {
    /// A clone's reference: its first 30 seconds.
    Reference,
    /// A conversion's source.
    Convert,
}

/// `POST /api/inference/audio/inputs/{input_id}/transcribe`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InputTranscript {
    /// The text.
    pub text: String,
    /// The language.
    #[serde(default)]
    pub language: Option<String>,
    /// The model.
    pub model: String,
}

/// A saved voice.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Voice {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// What it says.
    #[serde(default)]
    pub transcript: Option<String>,
    /// Its language.
    #[serde(default)]
    pub language: Option<String>,
    /// Seconds.
    pub duration_s: f64,
    /// Samples a second.
    pub sample_rate: u32,
    /// Saved, ISO 8601.
    pub created_at: String,
    /// Its file, with a key.
    pub url: String,
}

/// `GET /api/inference/audio/voices`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Voices {
    /// Every saved voice.
    pub voices: Vec<Voice>,
}

/// A change to a saved voice: only the fields set change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct VoiceChange {
    /// A new name, 1 to 80 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What it says, up to 4000 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// Its language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// `POST /api/inference/audio/run`: one run of Studio's Audio page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AudioRunRequest {
    /// What to do.
    pub workflow: Workflow,
    /// A downloaded model to load first, where Studio switches models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The text; needed except for a conversion or a separation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Instructions, up to 4000 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// The audio it takes, by role (`reference`, `source`, `emotion`,
    /// `target`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, AudioSource>,
    /// Music: `song`, `sfx` or `edit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Takes, 1 to 4.
    pub variations: u8,
    /// Seconds of music, 0.5 to 600.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f64>,
    /// A speed, 0.25 to 4.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// A seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// An edit, as Studio's Audio page writes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit: Option<Value>,
    /// A conversion's settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub convert: Option<Value>,
    /// Single-valued options of the model.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, Value>,
    /// An id to stop this run with [`Client::audio_cancel`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_id: Option<String>,
}

impl AudioRunRequest {
    /// Speak `text` with the loaded model.
    #[must_use]
    pub fn speak(text: &str) -> Self {
        Self {
            workflow: Workflow::Speak,
            model: None,
            text: Some(text.to_owned()),
            language: None,
            instructions: None,
            inputs: BTreeMap::new(),
            mode: None,
            variations: 1,
            duration_s: None,
            speed: None,
            seed: None,
            edit: None,
            convert: None,
            options: BTreeMap::new(),
            cancel_id: None,
        }
    }

    /// Why Studio would refuse it, or `None`.
    #[must_use]
    pub fn refusal(&self) -> Option<&'static str> {
        let wordless = matches!(self.workflow, Workflow::Convert | Workflow::Separate);
        if wordless && self.workflow == Workflow::Convert && self.text.is_some() {
            return Some("A conversion takes no text.");
        }
        if !wordless && self.text.as_deref().is_none_or(|t| t.trim().is_empty()) {
            return Some("text is required.");
        }
        if self.workflow == Workflow::Music && self.mode.is_none() {
            return Some("Pick a music mode: song, sfx or edit.");
        }
        if !(1..=4).contains(&self.variations) {
            return Some("variations is 1 to 4.");
        }
        if self
            .inputs
            .keys()
            .any(|k| !matches!(k.as_str(), "reference" | "source" | "emotion" | "target"))
        {
            return Some("inputs are reference, source, emotion or target.");
        }
        if self.inputs.values().any(|s| s.check().is_err()) {
            return Some("audio is named by an id of letters, digits, _ and -.");
        }
        if self
            .cancel_id
            .as_deref()
            .is_some_and(|id| !cancel_id_ok(id))
        {
            return Some("a cancel_id of 8 to 64 letters, digits, _ and -.");
        }
        for (name, value) in &self.options {
            let lower = name.to_ascii_lowercase();
            let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
            if words
                .iter()
                .any(|w| ["path", "paths", "file", "files", "dir", "url", "uri"].contains(w))
            {
                return Some("an option that names a file; audio is named by id in inputs.");
            }
            if value.is_object() || value.is_array() {
                return Some("an option must be a single value.");
            }
        }
        None
    }
}

fn cancel_id_ok(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// One clip a run made.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RunClip {
    /// Its id.
    pub id: String,
    /// `output` or a stem's name.
    #[serde(default)]
    pub role: Option<String>,
    /// Its file, with a key.
    pub url: String,
    /// Samples a second.
    pub sample_rate: u32,
    /// Seconds.
    pub duration_s: f64,
    /// The workflow.
    pub workflow: String,
    /// The seed used.
    #[serde(default)]
    pub seed: Option<i64>,
}

/// Audio sent inline, when keeping it failed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InlineAudio {
    /// Base64 bytes.
    pub data: String,
    /// `wav`.
    #[serde(default)]
    pub format: Option<String>,
    /// Samples a second.
    pub sample_rate: u32,
}

/// `POST /api/inference/audio/run`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AudioRun {
    /// The clips kept.
    #[serde(default)]
    pub clips: Vec<RunClip>,
    /// Clips of one separation share it.
    #[serde(default)]
    pub group_id: Option<String>,
    /// The model that ran.
    pub model: String,
    /// The audio inline, only when keeping it failed.
    #[serde(default)]
    pub audio: Option<InlineAudio>,
    /// Options the model does not take; not sent to it.
    #[serde(default)]
    pub ignored_options: Vec<String>,
    /// Studio's warnings.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// `POST /api/inference/audio/speech`: OpenAI's text to speech. The answer
/// is the audio's own bytes.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SpeechRequest {
    /// The text.
    pub input: String,
    /// A downloaded model to load first, where Studio switches models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// A saved voice's id, or a built-in speaker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// Audio to clone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<AudioSource>,
    /// What the reference says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_text: Option<String>,
    /// `wav`, `mp3`, `flac`, `opus`, `aac` or `pcm`; WAV when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_format: Option<String>,
    /// A speed, 0.25 to 4.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// Instructions for models that take them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// The language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// A seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
}

/// Options for speaking a chat's last message
/// (`POST /api/inference/audio/generate`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpeakOptions {
    /// A saved voice; the loaded model must clone.
    pub voice_id: Option<String>,
    /// A built-in speaker.
    pub voice: Option<String>,
    /// Keep the clip in Studio's gallery.
    pub persist: bool,
}

/// `POST /api/inference/audio/generate`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SpokenReply {
    /// The model.
    pub model: String,
    /// The clip kept, when kept.
    #[serde(default)]
    pub clip_id: Option<String>,
    /// The seed used.
    #[serde(default)]
    pub seed: Option<i64>,
    /// The audio.
    pub audio: InlineAudio,
}

/// `POST /api/inference/audio/analyze`: measure audio; nothing is saved.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Analysis {
    /// Seconds.
    pub duration_s: f64,
    /// Samples a second.
    pub sample_rate: u32,
    /// Channels.
    pub channels: u32,
    /// Loudness (BS.1770); none for silence.
    #[serde(default)]
    pub integrated_lufs: Option<f64>,
    /// True peak.
    #[serde(default)]
    pub true_peak_dbtp: Option<f64>,
    /// Clipped samples.
    pub clipped_samples: u64,
    /// Their share.
    pub clipping_ratio: f64,
    /// Where speech starts.
    #[serde(default)]
    pub speech_start_s: Option<f64>,
    /// Where it ends.
    #[serde(default)]
    pub speech_end_s: Option<f64>,
    /// What it says, when a text was given to check.
    #[serde(default)]
    pub transcript: Option<String>,
    /// 1 minus the word error rate against that text.
    #[serde(default)]
    pub match_score: Option<f64>,
}

/// An audio.cpp model Studio can offer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CatalogModel {
    /// Its id.
    pub id: String,
    /// Its Hub repo.
    pub repo_id: String,
    /// Its name.
    pub display_name: String,
    /// `tts`, `music`, `asr` or `sep`.
    #[serde(default)]
    pub task: String,
    /// What it can do.
    #[serde(default)]
    pub workflows: Vec<String>,
    /// Bytes.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// GiB it needs on the graphics card.
    #[serde(default)]
    pub estimated_resident_gb: Option<f64>,
    /// On Studio's computer.
    #[serde(default)]
    pub downloaded: bool,
    /// Why it cannot run here.
    #[serde(default)]
    pub unsupported_reason: Option<String>,
}

/// `GET /api/inference/audio/catalog`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Catalog {
    /// `hub`, `saved` or `cache`.
    pub source: String,
    /// Read, seconds since 1970.
    pub fetched_at: f64,
    /// The models.
    #[serde(default)]
    pub models: Vec<CatalogModel>,
}

/// `GET /api/whisper/update-status`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WhisperUpdate {
    /// whisper.cpp updates are offered here.
    #[serde(default)]
    pub supported: bool,
    /// A newer build exists.
    #[serde(default)]
    pub update_available: bool,
    /// The build is old.
    #[serde(default)]
    pub stale: bool,
    /// The build installed.
    #[serde(default)]
    pub installed_tag: Option<String>,
    /// The newest build.
    #[serde(default)]
    pub latest_tag: Option<String>,
    /// Days since install.
    #[serde(default)]
    pub age_days: Option<u32>,
    /// An update's job, as sent.
    #[serde(default)]
    pub job: Option<Value>,
}

/// `POST /api/youtube/transcript`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeTranscript {
    /// The video's id.
    pub video_id: String,
    /// Its page.
    pub url: String,
    /// Its title.
    pub title: String,
    /// Its channel.
    pub author: String,
    /// Seconds.
    pub length_seconds: u64,
    /// The captions' language.
    pub language: String,
    /// Its code.
    pub language_code: String,
    /// Captions made by YouTube, not the author.
    pub is_generated: bool,
    /// The text.
    pub text: String,
    /// Cut short.
    pub truncated: bool,
}

/// OpenAI's transcription forms (`json`, `verbose_json` and the like).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFormat {
    /// `{"text": ...}`.
    Json,
    /// The text alone.
    Text,
    /// With duration and segments.
    VerboseJson,
    /// With speakers, where the model tells them.
    DiarizedJson,
}

impl TextFormat {
    /// As Studio writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::VerboseJson => "verbose_json",
            Self::DiarizedJson => "diarized_json",
        }
    }
}

/// OpenAI's transcription or translation in JSON.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct OpenAiText {
    /// The text.
    pub text: String,
    /// `transcribe` or `translate`, in the verbose form.
    #[serde(default)]
    pub task: Option<String>,
    /// The language.
    #[serde(default)]
    pub language: Option<String>,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    /// Segments, as sent.
    #[serde(default)]
    pub segments: Vec<Value>,
}

fn recording(bytes: &[u8]) -> Result<(), BuildRefused> {
    if bytes.is_empty() {
        Err(BuildRefused::BadMedia("a recording that is not empty"))
    } else if bytes.len() > RAW_AUDIO_LIMIT {
        Err(BuildRefused::BadMedia("a recording of up to 25 MB"))
    } else {
        Ok(())
    }
}

fn stt_model(model: &SttModel) -> Result<(), BuildRefused> {
    if context_length_ok(model.context_length) {
        Ok(())
    } else {
        Err(BuildRefused::BadMedia(
            "a context of 0, or a multiple of 256 from 1024 to 65536",
        ))
    }
}

fn short(text: &str, max: usize, why: &'static str) -> Result<(), BuildRefused> {
    if text.chars().count() > max {
        Err(BuildRefused::BadMedia(why))
    } else {
        Ok(())
    }
}

impl Client {
    /// `GET /api/inference/audio/stt/status`, extending the downloaded
    /// check to `model` when given.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn stt_status(&self, key: &ApiKey, model: Option<&str>) -> Result<Request, BuildRefused> {
        self.read_at(Route::SttStatus, key, &[], Query::new().opt("model", model))
    }

    /// `GET /api/inference/audio/stt/capabilities`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn stt_capabilities(
        &self,
        key: &ApiKey,
        model: Option<&str>,
        engine: Option<SttEngine>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::SttCapabilities,
            key,
            &[],
            Query::new()
                .opt("model", model)
                .opt("engine", engine.map(SttEngine::as_str)),
        )
    }

    /// `POST /api/inference/audio/stt/download`, with a Hugging Face token
    /// for a gated repo when given.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] for a
    /// context Studio refuses.
    pub fn stt_download(
        &self,
        key: &ApiKey,
        model: &SttModel,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        stt_model(model)?;
        let request = self.send_json(Route::SttDownload, key, &[], model)?;
        Ok(match token {
            Some(token) => request.with_hf_token(token),
            None => request,
        })
    }

    /// `POST /api/inference/audio/stt/download/cancel`; partial files stay,
    /// so the same download picks up again.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_download`].
    pub fn stt_download_cancel(
        &self,
        key: &ApiKey,
        model: &SttModel,
    ) -> Result<Request, BuildRefused> {
        stt_model(model)?;
        self.send_json(Route::SttDownloadCancel, key, &[], model)
    }

    /// `POST /api/inference/audio/stt/load`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_download`].
    pub fn stt_load(&self, key: &ApiKey, model: &SttModel) -> Result<Request, BuildRefused> {
        stt_model(model)?;
        self.send_json(Route::SttLoad, key, &[], model)
    }

    /// `POST /api/inference/audio/stt/unload`: one engine, or all; with
    /// `model`, only when that model is the one held; `wait: false` skips
    /// an engine that is mid-transcription.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn stt_unload(
        &self,
        key: &ApiKey,
        engine: Option<SttEngine>,
        model: Option<&str>,
        wait: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .opt("engine", engine.map(SttEngine::as_str))
            .opt("model", model)
            .boolean("wait", (!wait).then_some(false));
        self.call(Route::SttUnload, Some(key), &[], query, None)
    }

    /// `POST /api/inference/audio/stt/validate`: is the repo a Whisper
    /// model, before downloading it.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_download`].
    pub fn stt_validate(
        &self,
        key: &ApiKey,
        model: &SttModel,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        stt_model(model)?;
        let request = self.send_json(Route::SttValidate, key, &[], model)?;
        Ok(match token {
            Some(token) => request.with_hf_token(token),
            None => request,
        })
    }

    /// `POST /api/inference/audio/transcribe`: the recording as base64 in
    /// JSON. [`Client::transcribe_raw`] sends a third fewer bytes.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] for an
    /// empty recording, one over 25 MB or a context Studio refuses.
    pub fn transcribe(
        &self,
        key: &ApiKey,
        audio: &[u8],
        options: &TranscribeOptions,
    ) -> Result<Request, BuildRefused> {
        recording(audio)?;
        if !context_length_ok(options.context_length) {
            return Err(BuildRefused::BadMedia(
                "a context of 0, or a multiple of 256 from 1024 to 65536",
            ));
        }
        let mut body = serde_json::json!({
            "audio": crate::wire::base64(audio),
            "fast": options.fast,
        });
        let fields = body.as_object_mut().expect("an object");
        for (name, value) in [
            ("model", options.model.clone()),
            ("language", options.language.clone()),
            ("engine", options.engine.map(|e| e.as_str().to_owned())),
            ("device", options.device.map(|d| d.as_str().to_owned())),
        ] {
            if let Some(value) = value {
                fields.insert(name.to_owned(), Value::String(value));
            }
        }
        if options.context_length != 0 {
            fields.insert(
                "context_length".to_owned(),
                Value::from(options.context_length),
            );
        }
        self.send_json(Route::Transcribe, key, &[], &body)
    }

    fn raw_query(options: &TranscribeOptions) -> Result<Query, BuildRefused> {
        if !context_length_ok(options.context_length) {
            return Err(BuildRefused::BadMedia(
                "a context of 0, or a multiple of 256 from 1024 to 65536",
            ));
        }
        Ok(Query::new()
            .opt("model", options.model.as_deref())
            .opt("language", options.language.as_deref())
            .flag("fast", options.fast)
            .opt("engine", options.engine.map(SttEngine::as_str))
            .opt("device", options.device.map(Device::as_str))
            .num(
                "context_length",
                (options.context_length != 0).then_some(options.context_length),
            )
            .flag("timestamps", options.timestamps))
    }

    /// `POST /api/inference/audio/transcribe/raw`: the recording's own
    /// bytes, in any common format; the whole answer reads as
    /// [`Transcription`]. Nothing is saved.
    ///
    /// # Errors
    ///
    /// As [`Client::transcribe`].
    pub fn transcribe_raw(
        &self,
        key: &ApiKey,
        audio: &[u8],
        options: &TranscribeOptions,
    ) -> Result<Request, BuildRefused> {
        recording(audio)?;
        let query = Self::raw_query(options)?;
        self.call(
            Route::TranscribeRaw,
            Some(key),
            &[],
            query,
            Some((audio.to_vec(), "application/octet-stream".to_owned())),
        )
    }

    /// `POST /api/inference/audio/transcribe/raw?stream=true`: the same,
    /// answered as JSON lines read with [`LineReader`], and saved as a
    /// transcript titled `title` when it has text.
    ///
    /// # Errors
    ///
    /// As [`Client::transcribe`], and [`BuildRefused::BadMedia`] for a
    /// title over 255 characters.
    pub fn transcribe_raw_stream(
        &self,
        key: &ApiKey,
        audio: &[u8],
        options: &TranscribeOptions,
        title: &str,
    ) -> Result<Request, BuildRefused> {
        recording(audio)?;
        short(title, 255, "a title of up to 255 characters")?;
        let query = Self::raw_query(options)?
            .flag("stream", true)
            .text("title", title);
        Ok(self
            .call(
                Route::TranscribeRaw,
                Some(key),
                &[],
                query,
                Some((audio.to_vec(), "application/octet-stream".to_owned())),
            )?
            .accepting("application/x-ndjson"))
    }

    /// `POST /api/inference/audio/transcribe/source`: stored audio by id,
    /// answered as JSON lines and saved as a transcript. `model` is
    /// needed here.
    ///
    /// # Errors
    ///
    /// As [`Client::transcribe`], and [`BuildRefused::BadPart`] for an id
    /// Studio refuses.
    pub fn transcribe_source(
        &self,
        key: &ApiKey,
        source: &AudioSource,
        model: &str,
        options: &TranscribeOptions,
        title: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        source.check()?;
        if model.is_empty() || model.len() > 512 {
            return Err(BuildRefused::BadMedia("a model id of 1 to 512 characters"));
        }
        if !context_length_ok(options.context_length) {
            return Err(BuildRefused::BadMedia(
                "a context of 0, or a multiple of 256 from 1024 to 65536",
            ));
        }
        if let Some(title) = title {
            short(title, 255, "a title of up to 255 characters")?;
        }
        let mut body = serde_json::json!({
            "source": source.json(),
            "model": model,
            "timestamps": options.timestamps,
        });
        let fields = body.as_object_mut().expect("an object");
        for (name, value) in [
            ("language", options.language.clone()),
            ("engine", options.engine.map(|e| e.as_str().to_owned())),
            ("device", options.device.map(|d| d.as_str().to_owned())),
            ("title", title.map(str::to_owned)),
        ] {
            if let Some(value) = value {
                fields.insert(name.to_owned(), Value::String(value));
            }
        }
        if options.context_length != 0 {
            fields.insert(
                "context_length".to_owned(),
                Value::from(options.context_length),
            );
        }
        Ok(self
            .send_json(Route::TranscribeSource, key, &[], &body)?
            .accepting("application/x-ndjson"))
    }

    /// `POST /api/inference/audio/transcriptions`: OpenAI's form, the
    /// recording as a file part. [`TextFormat::Text`] answers with the text
    /// alone; the others read as [`OpenAiText`].
    ///
    /// # Errors
    ///
    /// As [`Client::transcribe`].
    pub fn transcriptions(
        &self,
        key: &ApiKey,
        file_name: &str,
        audio: &[u8],
        options: &TranscribeOptions,
        format: TextFormat,
    ) -> Result<Request, BuildRefused> {
        recording(audio)?;
        let form = Form::new()
            .file("file", file_name, audio)
            .text("response_format", format.as_str())
            .opt("model", options.model.clone())
            .opt("language", options.language.clone())
            .opt("device", options.device.map(|d| d.as_str().to_owned()))
            .finish();
        let request = self.call(
            Route::Transcriptions,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )?;
        Ok(if format == TextFormat::Text {
            request.accepting("text/plain")
        } else {
            request
        })
    }

    /// `POST /api/inference/audio/translations`: speech to English text
    /// with a multilingual Whisper model.
    ///
    /// # Errors
    ///
    /// As [`Client::transcribe`], and [`BuildRefused::BadMedia`] for
    /// [`TextFormat::DiarizedJson`], which translation does not give.
    pub fn translations(
        &self,
        key: &ApiKey,
        file_name: &str,
        audio: &[u8],
        options: &TranscribeOptions,
        format: TextFormat,
    ) -> Result<Request, BuildRefused> {
        recording(audio)?;
        if format == TextFormat::DiarizedJson {
            return Err(BuildRefused::BadMedia("json, text or verbose_json"));
        }
        let form = Form::new()
            .file("file", file_name, audio)
            .text("response_format", format.as_str())
            .opt("model", options.model.clone())
            .opt("device", options.device.map(|d| d.as_str().to_owned()))
            .finish();
        let request = self.call(
            Route::Translations,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )?;
        Ok(if format == TextFormat::Text {
            request.accepting("text/plain")
        } else {
            request
        })
    }

    /// `GET /api/inference/audio/transcripts`, newest first, up to `limit`
    /// (1 to 200) before `before`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadPart`] for a
    /// limit Studio refuses.
    pub fn transcripts(
        &self,
        key: &ApiKey,
        limit: u32,
        before: Option<&str>,
        archived: bool,
    ) -> Result<Request, BuildRefused> {
        if !(1..=200).contains(&limit) {
            return Err(BuildRefused::BadPart);
        }
        let query = Query::new()
            .num("limit", Some(limit))
            .opt("before", before)
            .flag("archived", archived);
        self.read_at(Route::Transcripts, key, &[], query)
    }

    /// `DELETE /api/inference/audio/transcripts`: every transcript not
    /// archived.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn transcripts_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::TranscriptsClear, key, &[], Query::new())
    }

    /// `GET /api/inference/audio/transcripts/{transcript_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadPart`] for an id
    /// that cannot be a path part.
    pub fn transcript(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::Transcript,
            key,
            &[("transcript_id", id)],
            Query::new(),
        )
    }

    /// `PATCH /api/inference/audio/transcripts/{transcript_id}`: archive or
    /// restore, and name speakers (`None` clears a name).
    ///
    /// # Errors
    ///
    /// As [`Client::transcript`], and [`BuildRefused::BadMedia`] for a
    /// change that changes nothing.
    pub fn transcript_update(
        &self,
        key: &ApiKey,
        id: &str,
        archived: Option<bool>,
        speaker_names: Option<&BTreeMap<String, Option<String>>>,
    ) -> Result<Request, BuildRefused> {
        if archived.is_none() && speaker_names.is_none() {
            return Err(BuildRefused::BadMedia("archive, restore or name speakers"));
        }
        let mut body = serde_json::Map::new();
        if let Some(archived) = archived {
            body.insert("archived".to_owned(), Value::Bool(archived));
        }
        if let Some(names) = speaker_names {
            body.insert(
                "speaker_names".to_owned(),
                serde_json::to_value(names).unwrap_or_default(),
            );
        }
        self.send_json(
            Route::TranscriptUpdate,
            key,
            &[("transcript_id", id)],
            &body,
        )
    }

    /// `DELETE /api/inference/audio/transcripts/{transcript_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::transcript`].
    pub fn transcript_delete(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::TranscriptDelete,
            key,
            &[("transcript_id", id)],
            Query::new(),
        )
    }

    /// `GET /api/inference/audio/gallery`: up to `limit` (1 to 200) clips,
    /// after `cursor`.
    ///
    /// # Errors
    ///
    /// As [`Client::transcripts`].
    pub fn audio_gallery(
        &self,
        key: &ApiKey,
        limit: u32,
        cursor: Option<&AudioCursor>,
        archived: bool,
    ) -> Result<Request, BuildRefused> {
        if !(1..=200).contains(&limit) {
            return Err(BuildRefused::BadPart);
        }
        let mut query = Query::new().num("limit", Some(limit));
        if let Some(cursor) = cursor {
            query = query
                .num("before_mtime", Some(cursor.mtime))
                .text("before_id", &cursor.id)
                .num("before_pin", cursor.pin);
        }
        self.read_at(
            Route::AudioGallery,
            key,
            &[],
            query.flag("archived", archived),
        )
    }

    /// `DELETE /api/inference/audio/gallery`: every clip not archived, or
    /// only one workflow's.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn audio_gallery_clear(
        &self,
        key: &ApiKey,
        workflow: Option<Workflow>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::AudioGalleryClear,
            key,
            &[],
            Query::new().opt("workflow", workflow.map(Workflow::as_str)),
        )
    }

    /// `DELETE /api/inference/audio/gallery/group/{group_id}`: every clip
    /// of one run.
    ///
    /// # Errors
    ///
    /// As [`Client::transcript`].
    pub fn audio_group_delete(&self, key: &ApiKey, group: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::AudioGroupDelete,
            key,
            &[("group_id", group)],
            Query::new(),
        )
    }

    /// `DELETE /api/inference/audio/gallery/{audio_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadPart`] for an id
    /// Studio refuses.
    pub fn audio_clip_delete(&self, key: &ApiKey, clip: &str) -> Result<Request, BuildRefused> {
        audio_id(clip)?;
        self.read_at(
            Route::AudioClipDelete,
            key,
            &[("audio_id", clip)],
            Query::new(),
        )
    }

    /// `PATCH /api/inference/audio/gallery/{audio_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_clip_update(
        &self,
        key: &ApiKey,
        clip: &str,
        flags: Flags,
    ) -> Result<Request, BuildRefused> {
        audio_id(clip)?;
        self.send_json(Route::AudioClipUpdate, key, &[("audio_id", clip)], &flags)
    }

    /// `GET /api/inference/audio/gallery/{audio_id}/file`: WAV.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_clip_file(&self, key: &ApiKey, clip: &str) -> Result<Request, BuildRefused> {
        audio_id(clip)?;
        Ok(self
            .read_at(
                Route::AudioClipFile,
                key,
                &[("audio_id", clip)],
                Query::new(),
            )?
            .accepting("audio/wav"))
    }

    /// `GET /api/inference/audio/gallery/{audio_id}/signed-url`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_clip_signed_url(&self, key: &ApiKey, clip: &str) -> Result<Request, BuildRefused> {
        audio_id(clip)?;
        self.read_at(
            Route::AudioClipSignedUrl,
            key,
            &[("audio_id", clip)],
            Query::new(),
        )
    }

    /// `GET /api/inference/audio/gallery/{audio_id}/file-signed`: the clip
    /// through its link. No key goes with it.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadMedia`] for a link to another route.
    pub fn audio_clip_file_signed(&self, link: &SignedLink) -> Result<Request, BuildRefused> {
        self.signed(
            Route::AudioClipFileSigned,
            "/api/inference/audio/gallery/",
            link,
        )
        .map(|r| r.accepting("audio/wav"))
    }

    /// A request to `route` through `link`, which must be one to
    /// `{prefix}{id}/file-signed`.
    pub(crate) fn signed(
        &self,
        route: Route,
        prefix: &str,
        link: &SignedLink,
    ) -> Result<Request, BuildRefused> {
        let id = link
            .path()
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix("/file-signed"));
        match id {
            Some(id) if !id.is_empty() && !id.contains('/') => {
                self.build_at(route, None, link.as_str().to_owned(), None)
            }
            _ => Err(BuildRefused::BadMedia("a link to another route")),
        }
    }

    /// `POST /api/inference/audio/gallery/{audio_id}/move`: after another
    /// clip, or first with `None`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_clip_move(
        &self,
        key: &ApiKey,
        clip: &str,
        after: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        audio_id(clip)?;
        let body = serde_json::json!({ "after_id": after });
        self.send_json(Route::AudioClipMove, key, &[("audio_id", clip)], &body)
    }

    /// `POST /api/inference/audio/gallery/{audio_id}/project`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_clip_to_project(
        &self,
        key: &ApiKey,
        clip: &str,
        project: &str,
    ) -> Result<Request, BuildRefused> {
        audio_id(clip)?;
        if project.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = serde_json::json!({ "project_id": project });
        self.send_json(Route::AudioClipToProject, key, &[("audio_id", clip)], &body)
    }

    /// `GET /api/inference/audio/gallery/{audio_id}/source/file`: the
    /// upload a conversion was made from.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_clip_source_file(
        &self,
        key: &ApiKey,
        clip: &str,
    ) -> Result<Request, BuildRefused> {
        audio_id(clip)?;
        Ok(self
            .read_at(
                Route::AudioClipSourceFile,
                key,
                &[("audio_id", clip)],
                Query::new(),
            )?
            .accepting("audio/wav"))
    }

    /// `POST /api/inference/audio/generate`: speak the chat's last user
    /// message, as Studio's read aloud does. The chat goes with
    /// `"enable_tools": false`, like every chat FlintTrade sends.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], [`BuildRefused::StreamFlagMismatch`]
    /// for a streamed chat, and [`BuildRefused::BadPart`] for a voice id
    /// Studio refuses.
    pub fn audio_generate(
        &self,
        key: &ApiKey,
        chat: &ChatRequest,
        speak: &SpeakOptions,
    ) -> Result<Request, BuildRefused> {
        if chat.stream {
            return Err(BuildRefused::StreamFlagMismatch);
        }
        let mut body = without_tools(chat);
        let fields = body.as_object_mut().expect("an object");
        if let Some(voice) = &speak.voice_id {
            audio_id(voice)?;
            fields.insert("voice_id".to_owned(), Value::String(voice.clone()));
        }
        if let Some(voice) = &speak.voice {
            short(voice, 200, "a speaker of up to 200 characters")?;
            fields.insert("voice".to_owned(), Value::String(voice.clone()));
        }
        fields.insert("persist".to_owned(), Value::Bool(speak.persist));
        self.send_json(Route::AudioGenerate, key, &[], &body)
    }

    /// `POST /api/inference/audio/inputs?name=`: a recording in any common
    /// format, kept as WAV for a while. The same audio again answers 200
    /// with the first upload.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] for an
    /// empty recording or a name over 255 characters.
    pub fn audio_input_upload(
        &self,
        key: &ApiKey,
        name: &str,
        audio: &[u8],
    ) -> Result<Request, BuildRefused> {
        if audio.is_empty() {
            return Err(BuildRefused::BadMedia("a recording that is not empty"));
        }
        short(name, 255, "a name of up to 255 characters")?;
        self.call(
            Route::AudioInputUpload,
            Some(key),
            &[],
            Query::new().text("name", name),
            Some((audio.to_vec(), "application/octet-stream".to_owned())),
        )
    }

    /// `DELETE /api/inference/audio/inputs/{input_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_input_delete(&self, key: &ApiKey, input: &str) -> Result<Request, BuildRefused> {
        audio_id(input)?;
        self.read_at(
            Route::AudioInputDelete,
            key,
            &[("input_id", input)],
            Query::new(),
        )
    }

    /// `GET /api/inference/audio/inputs/{input_id}/file`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_input_file(&self, key: &ApiKey, input: &str) -> Result<Request, BuildRefused> {
        audio_id(input)?;
        Ok(self
            .read_at(
                Route::AudioInputFile,
                key,
                &[("input_id", input)],
                Query::new(),
            )?
            .accepting("audio/wav"))
    }

    /// `POST /api/inference/audio/inputs/{input_id}/transcribe`: what an
    /// upload, a clip or a voice says (clips and voices go by the path id
    /// `source` and a query). Nothing is saved.
    ///
    /// # Errors
    ///
    /// As [`Client::transcribe_source`].
    pub fn audio_input_transcribe(
        &self,
        key: &ApiKey,
        source: &AudioSource,
        model: &str,
        options: &TranscribeOptions,
        purpose: InputPurpose,
    ) -> Result<Request, BuildRefused> {
        source.check()?;
        if model.is_empty() || model.len() > 512 {
            return Err(BuildRefused::BadMedia("a model id of 1 to 512 characters"));
        }
        if !context_length_ok(options.context_length) {
            return Err(BuildRefused::BadMedia(
                "a context of 0, or a multiple of 256 from 1024 to 65536",
            ));
        }
        let (path_id, query) = match source {
            AudioSource::Input(id) => (id.as_str(), Query::new()),
            AudioSource::Clip(id) => ("source", Query::new().text("clip_id", id)),
            AudioSource::Voice(id) => ("source", Query::new().text("voice_id", id)),
        };
        let mut body = serde_json::json!({
            "model": model,
            "purpose": purpose,
        });
        let fields = body.as_object_mut().expect("an object");
        for (name, value) in [
            ("language", options.language.clone()),
            ("engine", options.engine.map(|e| e.as_str().to_owned())),
            ("device", options.device.map(|d| d.as_str().to_owned())),
        ] {
            if let Some(value) = value {
                fields.insert(name.to_owned(), Value::String(value));
            }
        }
        if options.context_length != 0 {
            fields.insert(
                "context_length".to_owned(),
                Value::from(options.context_length),
            );
        }
        self.call(
            Route::AudioInputTranscribe,
            Some(key),
            &[("input_id", path_id)],
            query,
            crate::client::json_body(&body),
        )
    }

    /// `POST /api/inference/audio/run`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] with why
    /// Studio would refuse the run ([`AudioRunRequest::refusal`]).
    pub fn audio_run(&self, key: &ApiKey, run: &AudioRunRequest) -> Result<Request, BuildRefused> {
        if let Some(why) = run.refusal() {
            return Err(BuildRefused::BadMedia(why));
        }
        self.send_json(Route::AudioRun, key, &[], run)
    }

    /// `POST /api/inference/audio/speech`: the answer is the audio file.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] for no
    /// text or a reference text over 4000 characters.
    pub fn audio_speech(
        &self,
        key: &ApiKey,
        speech: &SpeechRequest,
    ) -> Result<Request, BuildRefused> {
        if speech.input.is_empty() {
            return Err(BuildRefused::BadMedia("text to speak"));
        }
        if let Some(text) = &speech.reference_text {
            short(text, 4000, "a reference text of up to 4000 characters")?;
        }
        if let Some(reference) = &speech.reference {
            reference.check()?;
        }
        Ok(self
            .send_json(Route::AudioSpeech, key, &[], speech)?
            .accepting("audio/*"))
    }

    /// `POST /api/inference/audio/analyze`: measure audio, and check it
    /// says `expected` when given.
    ///
    /// # Errors
    ///
    /// As [`Client::transcribe_source`].
    pub fn audio_analyze(
        &self,
        key: &ApiKey,
        source: &AudioSource,
        expected: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        source.check()?;
        let mut body = source.json();
        if let Some(text) = expected {
            short(text, 20000, "a text of up to 20000 characters")?;
            body["expected_text"] = Value::String(text.to_owned());
        }
        self.send_json(Route::AudioAnalyze, key, &[], &body)
    }

    /// `POST /api/inference/audio/cancel`: stop the run sent with
    /// `cancel_id`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] for an id
    /// Studio refuses.
    pub fn audio_cancel(&self, key: &ApiKey, cancel_id: &str) -> Result<Request, BuildRefused> {
        if !cancel_id_ok(cancel_id) {
            return Err(BuildRefused::BadMedia(
                "a cancel_id of 8 to 64 letters, digits, _ and -",
            ));
        }
        let body = serde_json::json!({ "cancel_id": cancel_id });
        self.send_json(Route::AudioCancel, key, &[], &body)
    }

    /// `GET /api/inference/audio/catalog`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn audio_catalog(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::AudioCatalog, key, &[], Query::new())
    }

    /// `POST /api/inference/audio/download-plan`: the repos and files an
    /// audio model needs; read as [`crate::images::DownloadPlan`].
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn audio_download_plan(
        &self,
        key: &ApiKey,
        load: &LoadRequest,
    ) -> Result<Request, BuildRefused> {
        self.send_json(Route::AudioDownloadPlan, key, &[], load)
    }

    /// `GET /api/inference/audio/voices`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn audio_voices(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::AudioVoices, key, &[], Query::new())
    }

    /// `POST /api/inference/audio/voices`: save a voice from an upload or a
    /// clip.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] for a
    /// voice as the source or fields Studio refuses.
    pub fn audio_voice_create(
        &self,
        key: &ApiKey,
        source: &AudioSource,
        name: &str,
        transcript: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        source.check()?;
        if matches!(source, AudioSource::Voice(_)) {
            return Err(BuildRefused::BadMedia(
                "a voice is saved from an upload or a clip",
            ));
        }
        voice_name(name)?;
        if let Some(text) = transcript {
            short(text, 4000, "a transcript of up to 4000 characters")?;
        }
        let body = serde_json::json!({
            "source": source.json(),
            "name": name,
            "transcript": transcript,
        });
        self.send_json(Route::AudioVoiceCreate, key, &[], &body)
    }

    /// `PATCH /api/inference/audio/voices/{voice_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_voice_create`].
    pub fn audio_voice_update(
        &self,
        key: &ApiKey,
        voice: &str,
        change: &VoiceChange,
    ) -> Result<Request, BuildRefused> {
        audio_id(voice)?;
        if let Some(name) = &change.name {
            voice_name(name)?;
        }
        if let Some(text) = &change.transcript {
            short(text, 4000, "a transcript of up to 4000 characters")?;
        }
        self.send_json(Route::AudioVoiceUpdate, key, &[("voice_id", voice)], change)
    }

    /// `DELETE /api/inference/audio/voices/{voice_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_voice_delete(&self, key: &ApiKey, voice: &str) -> Result<Request, BuildRefused> {
        audio_id(voice)?;
        self.read_at(
            Route::AudioVoiceDelete,
            key,
            &[("voice_id", voice)],
            Query::new(),
        )
    }

    /// `GET /api/inference/audio/voices/{voice_id}/file`.
    ///
    /// # Errors
    ///
    /// As [`Client::audio_clip_delete`].
    pub fn audio_voice_file(&self, key: &ApiKey, voice: &str) -> Result<Request, BuildRefused> {
        audio_id(voice)?;
        Ok(self
            .read_at(
                Route::AudioVoiceFile,
                key,
                &[("voice_id", voice)],
                Query::new(),
            )?
            .accepting("audio/wav"))
    }

    /// `GET /api/whisper/update-status`.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`].
    pub fn whisper_update_status(
        &self,
        key: &ApiKey,
        force_refresh: bool,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::WhisperUpdateStatus,
            key,
            &[],
            Query::new().flag("force_refresh", force_refresh),
        )
    }

    /// `POST /api/youtube/transcript`: a video's captions, fetched by
    /// Studio from YouTube, in the first of `languages` it has.
    ///
    /// # Errors
    ///
    /// As [`Client::stt_status`], and [`BuildRefused::BadMedia`] for a link
    /// over 2048 characters or more than eight languages.
    pub fn youtube_transcript(
        &self,
        key: &ApiKey,
        url: &str,
        languages: &[&str],
    ) -> Result<Request, BuildRefused> {
        if url.is_empty() || url.len() > 2048 {
            return Err(BuildRefused::BadMedia("a link of up to 2048 characters"));
        }
        if languages.len() > 8 || languages.iter().any(|l| l.len() > 64) {
            return Err(BuildRefused::BadMedia("up to eight language codes"));
        }
        let body = serde_json::json!({ "url": url, "languages": languages });
        self.send_json(Route::YoutubeTranscript, key, &[], &body)
    }
}

fn voice_name(name: &str) -> Result<(), BuildRefused> {
    let count = name.chars().count();
    if (1..=80).contains(&count) {
        Ok(())
    } else {
        Err(BuildRefused::BadMedia("a name of 1 to 80 characters"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_contexts_follow_studios_rule() {
        for ok in [0, 1024, 1280, 65536] {
            assert!(context_length_ok(ok), "{ok}");
        }
        for bad in [1, 512, 1023, 1100, 65792] {
            assert!(!context_length_ok(bad), "{bad}");
        }
    }

    #[test]
    fn json_lines_read_in_any_pieces() {
        let stream = b"{\"type\":\"progress\",\"text\":\"\"}\n{\"type\":\"heartbeat\"}\n\
            {\"type\":\"complete\",\"text\":\"Bought the dip.\",\"model\":\"m\",\"record\":null}\n";
        let mut whole = LineReader::new();
        let events = whole.feed(stream).unwrap();
        assert_eq!(events.len(), 3);
        let mut bytewise = LineReader::new();
        let mut again = Vec::new();
        for byte in stream {
            again.extend(bytewise.feed(&[*byte]).unwrap());
        }
        assert_eq!(again, events);
    }
}
