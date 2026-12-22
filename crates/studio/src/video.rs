//! Video (`/api/inference/video`, `/api/inference/videos` and the video
//! presets): loading a video model, making a clip and its queue, OpenAI's
//! video jobs, the gallery with frames, exports and sound tracks, and
//! restyling a short clip.
//!
//! Nothing here is a trading tool, and video generation does not fit an
//! 8 GB card; FlintTrade covers it so every route of Studio has a typed
//! call, and the desk sends none of it. Every route goes with the user's
//! full key, except the signed link to one clip. Studio's `/v1/videos`
//! paths are the same handlers as `/api/inference/videos` and are not
//! built twice. Restyle's setup downloads about 30 GB and installs an
//! engine; Studio keeps it to its own window.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::audio::Flags;
use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::hub::HfToken;
use crate::images::{Lora, never_sent, preset_name, with_token};
use crate::key::ApiKey;
use crate::wire::{Form, SignedLink};

/// The most frames Studio makes in one clip.
pub const MAX_FRAMES: u32 = 1024;

/// The most frames a restyle takes.
pub const RESTYLE_FRAMES: usize = 121;

/// The largest restyle upload: 512 MB.
pub const RESTYLE_LIMIT: usize = 512 * 1024 * 1024;

/// `POST /api/inference/video/load` and its download plan. Settings not
/// named here go in [`VideoLoad::more`].
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VideoLoad {
    /// The model's repo, file or folder.
    pub model_path: String,
    /// A GGUF file in the repo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_filename: Option<String>,
    /// `gguf`, `single_file` or `pipeline`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_kind: Option<String>,
    /// The base pipeline for a single file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_repo: Option<String>,
    /// `auto`, `fast`, `balanced` or `low_vram`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mode: Option<String>,
    /// LoRAs, up to eight.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub loras: Vec<Lora>,
    /// An id for this load, so an unload cancels only it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_token: Option<String>,
    /// Studio's other load settings, as it names them.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// `POST /api/inference/video/generate`. Settings not named here (first
/// and last frames, references, flow shift) go in [`VideoRequest::more`].
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VideoRequest {
    /// The prompt.
    pub prompt: String,
    /// What to avoid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
    /// Pixels, 32 to 2048.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Pixels, 32 to 2048.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Frames, 1 to 1024.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_frames: Option<u32>,
    /// Frames a second, 1 to 120.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    /// Steps, 1 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// Guidance, 0 to 20.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guidance: Option<f64>,
    /// A seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Studio's other settings, as it names them.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

impl VideoRequest {
    /// `prompt` at the loaded model's defaults.
    #[must_use]
    pub fn new(prompt: &str) -> Self {
        Self {
            prompt: prompt.to_owned(),
            ..Self::default()
        }
    }

    /// Why Studio would refuse it, or `None`.
    #[must_use]
    pub fn refusal(&self) -> Option<&'static str> {
        let side = |s: Option<u32>| s.is_none_or(|s| (32..=2048).contains(&s));
        if self.prompt.is_empty() {
            Some("a prompt")
        } else if !side(self.width) || !side(self.height) {
            Some("a width and height from 32 to 2048")
        } else if self
            .num_frames
            .is_some_and(|f| !(1..=MAX_FRAMES).contains(&f))
        {
            Some("1 to 1024 frames")
        } else if self.fps.is_some_and(|f| !(1..=120).contains(&f)) {
            Some("1 to 120 frames a second")
        } else if self.steps.is_some_and(|s| !(1..=100).contains(&s)) {
            Some("steps from 1 to 100")
        } else if self.guidance.is_some_and(|g| !(0.0..=20.0).contains(&g)) {
            Some("guidance from 0 to 20")
        } else if self.seed.is_some_and(|s| s > (1 << 53) - 1) {
            Some("a seed that JSON keeps exactly")
        } else {
            None
        }
    }
}

/// A clip in Studio's gallery.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GalleryVideo {
    /// Its id.
    pub id: String,
    /// Its file, with a key.
    pub url: String,
    /// The prompt.
    pub prompt: String,
    /// Pixels.
    pub width: u32,
    /// Pixels.
    pub height: u32,
    /// Frames.
    pub num_frames: u32,
    /// Frames a second.
    pub fps: u32,
    /// Seconds.
    pub duration_s: f64,
    /// It has sound.
    #[serde(default)]
    pub has_audio: bool,
    /// The seed.
    pub seed: i64,
    /// The model.
    #[serde(default)]
    pub model: Option<String>,
    /// Made, ISO 8601.
    pub created_at: String,
    /// Pinned.
    #[serde(default)]
    pub pinned: bool,
    /// Archived.
    #[serde(default)]
    pub archived: bool,
}

/// `GET /api/inference/video/gallery`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VideoPage {
    /// Pinned first, then newest.
    #[serde(default)]
    pub videos: Vec<GalleryVideo>,
    /// More follow.
    #[serde(default)]
    pub has_more: bool,
}

/// `POST /api/inference/video/generate`: started, or queued behind
/// another.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VideoStarted {
    /// `started` or `queued`.
    pub status: String,
    /// The clip's id, to follow with its progress.
    #[serde(default)]
    pub video_id: Option<String>,
    /// Its place in the queue.
    #[serde(default)]
    pub queue_position: Option<u32>,
    /// Seconds until it starts.
    #[serde(default)]
    pub eta_seconds: Option<f64>,
}

/// A clip waiting in the queue.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct QueuedVideo {
    /// Its id.
    pub video_id: String,
    /// `queued`, `starting`, `failed` or `cancelled`.
    pub status: String,
    /// Its place.
    #[serde(default)]
    pub queue_position: Option<u32>,
    /// Seconds until it starts.
    #[serde(default)]
    pub eta_seconds: Option<f64>,
    /// The prompt.
    #[serde(default)]
    pub prompt: Option<String>,
}

/// `GET /api/inference/video/queue`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VideoQueue {
    /// The caller's clips.
    #[serde(default)]
    pub jobs: Vec<QueuedVideo>,
}

/// `POST /api/inference/videos`: OpenAI's form of a clip request.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct VideoJobRequest {
    /// The prompt.
    pub prompt: String,
    /// The video model, where Studio switches models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Seconds, as a string (`"4"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<String>,
    /// `WIDTHxHEIGHT`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// A seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// What to avoid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
    /// Steps, 1 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
}

/// A video job's failure.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VideoJobError {
    /// Its code.
    pub code: String,
    /// Its message.
    pub message: String,
}

/// OpenAI's video job.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VideoJob {
    /// Its id.
    pub id: String,
    /// The model.
    pub model: String,
    /// `queued`, `in_progress`, `completed` or `failed`.
    pub status: String,
    /// Done, 0 to 100.
    #[serde(default)]
    pub progress: u8,
    /// Made, seconds since 1970.
    pub created_at: i64,
    /// Finished.
    #[serde(default)]
    pub completed_at: Option<i64>,
    /// `WIDTHxHEIGHT`.
    pub size: String,
    /// Seconds.
    pub seconds: String,
    /// The failure.
    #[serde(default)]
    pub error: Option<VideoJobError>,
    /// Its place in the queue.
    #[serde(default)]
    pub queue_position: Option<u32>,
}

/// `GET /api/inference/videos`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VideoJobs {
    /// The jobs.
    #[serde(default)]
    pub data: Vec<VideoJob>,
    /// More follow.
    #[serde(default)]
    pub has_more: bool,
    /// The last job's id, to page on with `after`.
    #[serde(default)]
    pub last_id: Option<String>,
}

/// `DELETE /api/inference/videos/{video_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VideoJobDeleted {
    /// The job.
    pub id: String,
    /// It went.
    pub deleted: bool,
}

/// Where a frame is taken.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrameAt {
    /// The first frame.
    First,
    /// The last frame.
    Last,
    /// At a time, in seconds.
    Seconds(f64),
}

impl FrameAt {
    fn query(self) -> String {
        match self {
            Self::First => "first".to_owned(),
            Self::Last => "last".to_owned(),
            Self::Seconds(s) => format!("{s}"),
        }
    }
}

/// A clip's export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// WebM (VP9).
    Webm,
    /// GIF.
    Gif,
}

/// A restyle job's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestyleFile {
    /// The clip sent.
    Input,
    /// Its edges.
    Control,
    /// The result.
    Output,
}

impl RestyleFile {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Control => "control",
            Self::Output => "output",
        }
    }
}

/// What restyle is sent: one clip, or frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestyleSource<'a> {
    /// One clip: its file name and bytes.
    Clip(&'a str, &'a [u8]),
    /// Frames, in order: each file name and bytes.
    Frames(&'a [(&'a str, &'a [u8])]),
}

impl RestyleSource<'_> {
    fn form<'f>(&self, form: Form<'f>) -> Result<Form<'f>, BuildRefused>
    where
        Self: 'f,
    {
        let size: usize = match self {
            Self::Clip(_, bytes) => bytes.len(),
            Self::Frames(frames) => frames.iter().map(|(_, b)| b.len()).sum(),
        };
        let empty = match self {
            Self::Clip(_, bytes) => bytes.is_empty(),
            Self::Frames(frames) => {
                frames.is_empty()
                    || frames.len() > RESTYLE_FRAMES
                    || frames.iter().any(|(_, b)| b.is_empty())
            }
        };
        if empty || size > RESTYLE_LIMIT {
            return Err(BuildRefused::BadMedia(
                "one clip, or 1 to 121 frames, of up to 512 MB",
            ));
        }
        Ok(match *self {
            Self::Clip(name, bytes) => form.file("video", name, bytes),
            Self::Frames(frames) => frames
                .iter()
                .fold(form, |form, (name, bytes)| form.file("frames", name, bytes)),
        })
    }
}

/// `GET /api/inference/video/restyle/status`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RestyleStatus {
    /// It can run.
    pub available: bool,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
    /// `engine`, `weights`.
    #[serde(default)]
    pub missing: Vec<String>,
    /// Studio's window can set it up here.
    #[serde(default)]
    pub can_setup: bool,
    /// Why it cannot be set up.
    #[serde(default)]
    pub refusal: Option<String>,
}

/// A restyle job's progress, as sent.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RestyleProgress {
    /// One is running.
    #[serde(default)]
    pub active: bool,
    /// The phase.
    #[serde(default)]
    pub phase: Option<String>,
    /// The job's id.
    #[serde(default)]
    pub id: Option<String>,
    /// The rest, as sent.
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

/// `POST /api/inference/video/restyle/preview`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RestylePreview {
    /// Frames it would take.
    pub frames: u32,
    /// Seconds.
    pub seconds: f64,
    /// Pixels.
    pub width: u32,
    /// Pixels.
    pub height: u32,
    /// The first frame, base64 JPEG.
    #[serde(default)]
    pub frame_jpeg: Option<String>,
    /// Its edges, base64 JPEG.
    #[serde(default)]
    pub edges_jpeg: Option<String>,
}

/// A video preset's settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoPresetParams {
    /// What to avoid.
    pub negative_prompt: String,
    /// Pixels, 32 to 2048.
    pub width: u32,
    /// Pixels, 32 to 2048.
    pub height: u32,
    /// Seconds.
    pub duration_seconds: f64,
    /// Steps.
    pub steps: u32,
    /// Guidance.
    pub guidance: f64,
    /// The flow shift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_shift: Option<f64>,
    /// The sound's flow shift.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_flow_shift: Option<f64>,
    /// Frames a second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
}

impl Default for VideoPresetParams {
    fn default() -> Self {
        Self {
            negative_prompt: String::new(),
            width: 768,
            height: 512,
            duration_seconds: 3.0,
            steps: 8,
            guidance: 1.0,
            flow_shift: None,
            audio_flow_shift: None,
            fps: None,
        }
    }
}

fn video_params(params: &VideoPresetParams) -> Result<(), BuildRefused> {
    let ok = (32..=2048).contains(&params.width)
        && (32..=2048).contains(&params.height)
        && params.duration_seconds > 0.0
        && params.duration_seconds <= 3600.0
        && (1..=100).contains(&params.steps)
        && (0.0..=20.0).contains(&params.guidance)
        && params.fps.is_none_or(|f| (1..=120).contains(&f));
    if ok {
        Ok(())
    } else {
        Err(BuildRefused::BadMedia("settings Studio takes for a clip"))
    }
}

impl Client {
    /// `POST /api/inference/video/download-plan`; read as
    /// [`crate::images::DownloadPlan`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::NotSent`] for a token or outside connection in
    /// [`VideoLoad::more`].
    pub fn video_download_plan(
        &self,
        key: &ApiKey,
        load: &VideoLoad,
    ) -> Result<Request, BuildRefused> {
        never_sent(&load.more)?;
        self.send_json(Route::VideoDownloadPlan, key, &[], load)
    }

    /// `POST /api/inference/video/load`; it reads a Hugging Face token
    /// only from its body, so `token` goes there.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`], and [`BuildRefused::BadMedia`]
    /// for more than eight LoRAs.
    pub fn video_load(
        &self,
        key: &ApiKey,
        load: &VideoLoad,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        never_sent(&load.more)?;
        if load.loras.len() > 8 {
            return Err(BuildRefused::BadMedia("up to eight LoRAs"));
        }
        let mut body = serde_json::to_value(load).unwrap_or_default();
        if let Some(token) = token {
            body["hf_token"] = Value::String(token.text().to_owned());
        }
        self.send_json(Route::VideoLoad, key, &[], &body)
    }

    /// `GET /api/inference/video/load-progress`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_load_progress(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::VideoLoadProgress, key, &[], Query::new())
    }

    /// `GET /api/inference/video/status`; read as
    /// [`crate::images::MediaStatus`].
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::VideoStatus, key, &[], Query::new())
    }

    /// `POST /api/inference/video/unload`: the model, or with
    /// `expected_load_id` only that load.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_unload(
        &self,
        key: &ApiKey,
        expected_load_id: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "expected_load_id": expected_load_id });
        self.send_json(Route::VideoUnload, key, &[], &body)
    }

    /// `POST /api/inference/video/fused-guidance/race`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_guidance_race(&self, key: &ApiKey, repeats: u32) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "repeats": repeats });
        self.send_json(Route::VideoGuidanceRace, key, &[], &body)
    }

    /// `POST /api/inference/video/generate`: returns at once; follow with
    /// [`Client::video_generate_progress`]. A token goes in its header.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`], and [`BuildRefused::BadMedia`]
    /// with why Studio would refuse it.
    pub fn video_generate(
        &self,
        key: &ApiKey,
        video: &VideoRequest,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        never_sent(&video.more)?;
        if let Some(why) = video.refusal() {
            return Err(BuildRefused::BadMedia(why));
        }
        Ok(with_token(
            self.send_json(Route::VideoGenerate, key, &[], video)?,
            token,
        ))
    }

    /// `GET /api/inference/video/generate-progress`, for one clip when
    /// given; read as [`crate::images::GenerateProgress`].
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_generate_progress(
        &self,
        key: &ApiKey,
        video: Option<&str>,
        preview: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("video_id", video).flag("preview", preview);
        self.read_at(Route::VideoGenerateProgress, key, &[], query)
    }

    /// `POST /api/inference/video/generate/cancel`: one clip, or the one
    /// rendering with `None`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`], and [`BuildRefused::BadPart`]
    /// for an empty id.
    pub fn video_generate_cancel(
        &self,
        key: &ApiKey,
        video: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        match video {
            Some(id) if id.trim().is_empty() => Err(BuildRefused::BadPart),
            Some(id) => self.send_json(
                Route::VideoGenerateCancel,
                key,
                &[],
                &serde_json::json!({ "video_id": id }),
            ),
            None => self.call(
                Route::VideoGenerateCancel,
                Some(key),
                &[],
                Query::new(),
                None,
            ),
        }
    }

    /// `GET /api/inference/video/queue`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_queue(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::VideoQueue, key, &[], Query::new())
    }

    /// `GET /api/inference/video/gallery`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_gallery(
        &self,
        key: &ApiKey,
        limit: u32,
        offset: u32,
        archived: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .num("limit", Some(limit))
            .num("offset", Some(offset))
            .flag("archived", archived);
        self.read_at(Route::VideoGallery, key, &[], query)
    }

    /// `DELETE /api/inference/video/gallery`: every clip not archived.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_gallery_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::VideoGalleryClear, key, &[], Query::new())
    }

    /// `DELETE /api/inference/video/gallery/{video_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`], and [`BuildRefused::BadPart`]
    /// for an id that cannot be a path part.
    pub fn video_delete(&self, key: &ApiKey, video: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::VideoDelete,
            key,
            &[("video_id", video)],
            Query::new(),
        )
    }

    /// `PATCH /api/inference/video/gallery/{video_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_update(
        &self,
        key: &ApiKey,
        video: &str,
        flags: Flags,
    ) -> Result<Request, BuildRefused> {
        self.send_json(Route::VideoUpdate, key, &[("video_id", video)], &flags)
    }

    /// `POST /api/inference/video/gallery/{video_id}/audio-input`: the
    /// clip's sound as an audio upload, trimmed from `start_s` to `end_s`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`], and [`BuildRefused::BadMedia`] for an
    /// end before the start or past an hour.
    pub fn video_audio_input(
        &self,
        key: &ApiKey,
        video: &str,
        start_s: f64,
        end_s: Option<f64>,
    ) -> Result<Request, BuildRefused> {
        let ok = (0.0..=3600.0).contains(&start_s)
            && end_s.is_none_or(|end| end > start_s && end <= 3600.0);
        if !ok {
            return Err(BuildRefused::BadMedia("a start and end within an hour"));
        }
        let body = serde_json::json!({ "start_s": start_s, "end_s": end_s });
        self.send_json(Route::VideoAudioInput, key, &[("video_id", video)], &body)
    }

    /// `GET /api/inference/video/gallery/{video_id}/export`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_export(
        &self,
        key: &ApiKey,
        video: &str,
        format: ExportFormat,
    ) -> Result<Request, BuildRefused> {
        let (name, accept) = match format {
            ExportFormat::Webm => ("webm", "video/webm"),
            ExportFormat::Gif => ("gif", "image/gif"),
        };
        Ok(self
            .read_at(
                Route::VideoExport,
                key,
                &[("video_id", video)],
                Query::new().text("format", name),
            )?
            .accepting(accept))
    }

    /// `GET /api/inference/video/gallery/{video_id}/file`: MP4.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_file(&self, key: &ApiKey, video: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(Route::VideoFile, key, &[("video_id", video)], Query::new())?
            .accepting("video/mp4"))
    }

    /// `GET /api/inference/video/gallery/{video_id}/frame`: a PNG of one
    /// frame, at most `max_px` (32 to 4096) on its long side.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`], and [`BuildRefused::BadMedia`] for a
    /// size or time Studio refuses.
    pub fn video_frame(
        &self,
        key: &ApiKey,
        video: &str,
        at: FrameAt,
        max_px: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        if max_px.is_some_and(|p| !(32..=4096).contains(&p))
            || matches!(at, FrameAt::Seconds(s) if !s.is_finite() || s < 0.0)
        {
            return Err(BuildRefused::BadMedia(
                "a time in the clip and 32 to 4096 pixels",
            ));
        }
        let query = Query::new().text("at", &at.query()).num("max_px", max_px);
        Ok(self
            .read_at(Route::VideoFrame, key, &[("video_id", video)], query)?
            .accepting("image/png"))
    }

    /// `GET /api/inference/video/gallery/{video_id}/signed-url`: a link
    /// that plays the clip without a key, for `ttl_s` seconds (60 to
    /// 43200; twelve hours when absent).
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`], and [`BuildRefused::BadMedia`] for a
    /// life Studio refuses.
    pub fn video_signed_url(
        &self,
        key: &ApiKey,
        video: &str,
        ttl_s: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        if ttl_s.is_some_and(|t| !(60..=12 * 3600).contains(&t)) {
            return Err(BuildRefused::BadMedia("a link life of 60 s to 12 h"));
        }
        self.read_at(
            Route::VideoSignedUrl,
            key,
            &[("video_id", video)],
            Query::new().num("ttl_s", ttl_s),
        )
    }

    /// `GET /api/inference/video/gallery/{video_id}/file-signed`: the clip
    /// through its link, from `range` when given. No key goes with it.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadMedia`] for a link to another route.
    pub fn video_file_signed(
        &self,
        link: &SignedLink,
        range: Option<(u64, Option<u64>)>,
    ) -> Result<Request, BuildRefused> {
        let mut request = self
            .signed(
                Route::VideoFileSigned,
                "/api/inference/video/gallery/",
                link,
            )?
            .accepting("video/mp4");
        if let Some((from, to)) = range {
            let to = to.map(|t| t.to_string()).unwrap_or_default();
            request
                .headers
                .push(("Range", format!("bytes={from}-{to}")));
        }
        Ok(request)
    }

    /// `POST /api/inference/video/gallery/{video_id}/move`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_move(
        &self,
        key: &ApiKey,
        video: &str,
        after: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "after_id": after });
        self.send_json(Route::VideoMove, key, &[("video_id", video)], &body)
    }

    /// `POST /api/inference/video/gallery/{video_id}/project`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_to_project(
        &self,
        key: &ApiKey,
        video: &str,
        project: &str,
    ) -> Result<Request, BuildRefused> {
        if project.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = serde_json::json!({ "project_id": project });
        self.send_json(Route::VideoToProject, key, &[("video_id", video)], &body)
    }

    /// `GET /api/inference/video/restyle/status`. Setting restyle up is
    /// left to Studio's own window.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn restyle_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::RestyleStatus, key, &[], Query::new())
    }

    /// `POST /api/inference/video/restyle/preview`: check a clip or frames
    /// before restyling.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`], and [`BuildRefused::BadMedia`]
    /// for nothing to send or more than Studio takes.
    pub fn restyle_preview(
        &self,
        key: &ApiKey,
        source: RestyleSource<'_>,
    ) -> Result<Request, BuildRefused> {
        let form = source.form(Form::new())?.finish();
        self.call(
            Route::RestylePreview,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )
    }

    /// `POST /api/inference/video/restyle`: restyle a clip or frames with
    /// `prompt`.
    ///
    /// # Errors
    ///
    /// As [`Client::restyle_preview`], and [`BuildRefused::BadMedia`] for
    /// an empty prompt.
    pub fn restyle(
        &self,
        key: &ApiKey,
        source: RestyleSource<'_>,
        prompt: &str,
        seed: Option<i64>,
    ) -> Result<Request, BuildRefused> {
        if prompt.trim().is_empty() {
            return Err(BuildRefused::BadMedia("a prompt"));
        }
        let form = source
            .form(Form::new().text("prompt", prompt))?
            .opt("seed", seed.map(|s| s.to_string()))
            .finish();
        self.call(Route::Restyle, Some(key), &[], Query::new(), Some(form))
    }

    /// `GET /api/inference/video/restyle/progress`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn restyle_progress(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::RestyleProgress, key, &[], Query::new())
    }

    /// `POST /api/inference/video/restyle/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn restyle_cancel(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(Route::RestyleCancel, Some(key), &[], Query::new(), None)
    }

    /// `POST /api/inference/video/restyle/unload`: the idle engine.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn restyle_unload(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(Route::RestyleUnload, Some(key), &[], Query::new(), None)
    }

    /// `GET /api/inference/video/restyle/{job_id}/{kind}.mp4`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn restyle_media(
        &self,
        key: &ApiKey,
        job: &str,
        file: RestyleFile,
    ) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(
                Route::RestyleMedia,
                key,
                &[("job_id", job), ("kind", file.as_str())],
                Query::new(),
            )?
            .accepting("video/mp4"))
    }

    /// `GET /api/inference/videos`: OpenAI's list, newest first with
    /// `newest_first`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_jobs(
        &self,
        key: &ApiKey,
        limit: u32,
        after: Option<&str>,
        newest_first: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .num("limit", Some(limit))
            .opt("after", after)
            .text("order", if newest_first { "desc" } else { "asc" });
        self.read_at(Route::VideoJobs, key, &[], query)
    }

    /// `POST /api/inference/videos`, as JSON, with a token in its header
    /// when given.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`], and [`BuildRefused::BadMedia`]
    /// for an empty prompt or steps outside 1 to 100.
    pub fn video_job_create(
        &self,
        key: &ApiKey,
        job: &VideoJobRequest,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        if job.prompt.is_empty() || job.steps.is_some_and(|s| !(1..=100).contains(&s)) {
            return Err(BuildRefused::BadMedia("a prompt and steps from 1 to 100"));
        }
        Ok(with_token(
            self.send_json(Route::VideoJobCreate, key, &[], job)?,
            token,
        ))
    }

    /// `GET /api/inference/videos/{video_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_job(&self, key: &ApiKey, video: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::VideoJob, key, &[("video_id", video)], Query::new())
    }

    /// `DELETE /api/inference/videos/{video_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_job_delete(&self, key: &ApiKey, video: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::VideoJobDelete,
            key,
            &[("video_id", video)],
            Query::new(),
        )
    }

    /// `GET /api/inference/videos/{video_id}/content`: the MP4.
    ///
    /// # Errors
    ///
    /// As [`Client::video_delete`].
    pub fn video_job_content(&self, key: &ApiKey, video: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(
                Route::VideoJobContent,
                key,
                &[("video_id", video)],
                Query::new(),
            )?
            .accepting("video/mp4"))
    }

    /// `GET /api/settings/generation-presets/video`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`].
    pub fn video_presets(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::VideoPresets, key, &[], Query::new())
    }

    /// `PUT /api/settings/generation-presets/video`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_download_plan`], and [`BuildRefused::BadMedia`]
    /// for a name or settings Studio refuses.
    pub fn video_presets_save(
        &self,
        key: &ApiKey,
        active: &str,
        current: &VideoPresetParams,
    ) -> Result<Request, BuildRefused> {
        preset_name(active)?;
        video_params(current)?;
        let body = serde_json::json!({ "activePreset": active, "currentParams": current });
        self.send_json(Route::VideoPresetsSave, key, &[], &body)
    }

    /// `PUT /api/settings/generation-presets/video/custom`.
    ///
    /// # Errors
    ///
    /// As [`Client::video_presets_save`].
    pub fn video_preset_save(
        &self,
        key: &ApiKey,
        preset: &crate::images::Preset<VideoPresetParams>,
    ) -> Result<Request, BuildRefused> {
        preset_name(&preset.name)?;
        video_params(&preset.params)?;
        self.send_json(Route::VideoPresetSave, key, &[], preset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studios_clip_rules_are_checked_first() {
        assert_eq!(VideoRequest::new("a candle").refusal(), None);
        let mut long = VideoRequest::new("a candle");
        long.num_frames = Some(MAX_FRAMES + 1);
        assert!(long.refusal().is_some());
        assert!(VideoRequest::new("").refusal().is_some());
    }

    #[test]
    fn frames_are_asked_for_as_studio_reads_them() {
        assert_eq!(FrameAt::First.query(), "first");
        assert_eq!(FrameAt::Seconds(1.5).query(), "1.5");
    }
}
