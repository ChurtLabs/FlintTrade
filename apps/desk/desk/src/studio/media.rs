//! The Studio window's Media tab: the speech models on Unsloth Studio's
//! computer, loading one on the processor, a recorded journal note turned
//! into text, and which image, video and speech models Studio holds.
//!
//! [`Media`] is one entity the desk keeps beside the other tabs. It reads
//! Studio's speech engines (`GET /api/inference/audio/stt/status`) and its
//! image and video models (`GET /api/inference/images/status`,
//! `GET /api/inference/video/status`), loads a downloaded speech model on
//! the processor (`POST /api/inference/audio/stt/load` with `device: cpu`),
//! and sends a recording's own bytes to `POST
//! /api/inference/audio/transcribe/raw`, which saves nothing. Everything
//! goes with the user's full key, and the speech model never takes the
//! graphics card from the decision model.
//!
//! Downloading speech models, making pictures, video and other audio, and
//! unloading Studio's image and video models stay in Studio's own screens.
//! What it never does: delete anything, or place, change or cancel an
//! order.

use std::time::Duration;

use flinttrade_studio::audio::{
    self as audio, Device, SttEngine, SttLoaded, SttModel, SttStatus, TranscribeOptions,
    Transcription,
};
use flinttrade_studio::client::{self, AnswerError, Client, Request};
use flinttrade_studio::images::MediaStatus;
use flinttrade_studio::key::Access;
use flinttrade_view::assistant::{Problem, Reach};
use flinttrade_view::media::{Held, MediaState, SpeechModel};
use flinttrade_view::words::media as w;
use gpui_kit::*;
use serde::de::DeserializeOwned;

use super::StudioRunner;
use crate::engine::http::{self, Failure, Limits};
use crate::logbook;

/// Reads.
const QUICK: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(30),
    body: 4 << 20,
};

/// A load or a transcription, which can take minutes on the processor.
const SLOW: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(600),
    body: 4 << 20,
};

/// The text a transcription gave.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    /// The text.
    pub text: String,
    /// Seconds of speech.
    pub seconds: Option<f64>,
    /// The model that wrote it.
    pub model: String,
}

/// The Media tab's state.
pub struct Media {
    runner: Entity<StudioRunner>,
    models: Vec<SpeechModel>,
    held: Held,
    heard: Option<Heard>,
    reading: bool,
    loading: bool,
    transcribing: bool,
    problem: Option<String>,
    reach: Reach,
    _subs: Vec<Subscription>,
}

impl Media {
    /// The tab on `runner`'s Studio.
    pub fn new(runner: Entity<StudioRunner>, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![cx.observe(&runner, |this, runner, cx| {
            let reach = runner.read(cx).reach();
            this.follow(reach, cx);
        })];
        let reach = runner.read(cx).reach();
        Self {
            runner,
            models: Vec::new(),
            held: Held::default(),
            heard: None,
            reading: false,
            loading: false,
            transcribing: false,
            problem: None,
            reach,
            _subs: subs,
        }
    }

    fn follow(&mut self, reach: Reach, cx: &mut Context<'_, Self>) {
        if reach == self.reach {
            return;
        }
        self.reach = reach;
        if reach == Reach::NotConnected {
            // The next Studio may be another one.
            self.models.clear();
            self.held = Held::default();
            self.heard = None;
        }
        cx.notify();
    }

    /// The speech models on Studio's computer.
    pub fn models(&self) -> &[SpeechModel] {
        &self.models
    }

    /// What Studio holds.
    pub const fn held(&self) -> &Held {
        &self.held
    }

    /// The last transcription.
    pub const fn heard(&self) -> Option<&Heard> {
        self.heard.as_ref()
    }

    /// The problem to show, a whole sentence.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Everything the rows, lines and buttons go by.
    pub fn state(&self) -> MediaState {
        MediaState {
            connected: self.reach == Reach::Ready,
            reading: self.reading,
            loading: self.loading,
            transcribing: self.transcribing,
        }
    }

    /// Reads the speech engines and the image and video models.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.reading {
            return;
        }
        let Some(speech) = self.build(cx, |c, k| c.stt_status(k, None)) else {
            return;
        };
        let Some(image) = self.build(cx, |c, k| c.image_status(k)) else {
            return;
        };
        let Some(video) = self.build(cx, |c, k| c.video_status(k)) else {
            return;
        };
        self.reading = true;
        self.problem = None;
        cx.notify();
        self.exchange::<SttStatus>(speech, QUICK, cx, |this, answer, cx| {
            this.reading = false;
            match answer {
                Ok(status) => {
                    let loaded = status.loaded().map(|(e, m)| (e, m.to_owned()));
                    this.models = status
                        .downloaded()
                        .into_iter()
                        .map(|(engine, model)| SpeechModel {
                            loaded: loaded.as_ref() == Some(&(engine, model.clone())),
                            engine: engine.as_str().to_owned(),
                            model,
                        })
                        .collect();
                    // A loaded model Studio does not list as downloaded
                    // (a custom repo) still shows.
                    if let Some((engine, model)) = &loaded
                        && !this.models.iter().any(|m| m.loaded)
                    {
                        this.models.push(SpeechModel {
                            engine: engine.as_str().to_owned(),
                            model: model.clone(),
                            loaded: true,
                        });
                    }
                    this.held.speech = loaded.map(|(engine, model)| {
                        let device = status
                            .engines()
                            .find(|(e, _)| *e == engine)
                            .and_then(|(_, s)| s.device.clone());
                        (model, engine.as_str().to_owned(), device)
                    });
                    this.held.read = true;
                }
                Err(error) => this.failed(&error, cx),
            }
        });
        self.exchange::<MediaStatus>(image, QUICK, cx, |this, answer, _cx| match answer {
            Ok(status) => {
                this.held.image = status
                    .loaded
                    .then(|| (status.repo_id.unwrap_or_default(), status.resident_mib));
            }
            Err(error) => logbook::note(&format!("media: image model not read: {error:?}")),
        });
        self.exchange::<MediaStatus>(video, QUICK, cx, |this, answer, _cx| match answer {
            Ok(status) => {
                this.held.video = status.loaded.then(|| status.repo_id.unwrap_or_default());
            }
            Err(error) => logbook::note(&format!("media: video model not read: {error:?}")),
        });
    }

    /// Loads the speech model a row names, on the processor.
    pub fn load(&mut self, key: &str, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.loading || self.transcribing {
            return;
        }
        let Some(chosen) = flinttrade_view::media::chosen(&self.models, key).cloned() else {
            return;
        };
        let Some(engine) = engine_of(&chosen.engine) else {
            return;
        };
        let model = SttModel {
            engine: Some(engine),
            ..SttModel::on_processor(&chosen.model)
        };
        let Some(request) = self.build(cx, |c, k| c.stt_load(k, &model)) else {
            return;
        };
        self.loading = true;
        self.problem = None;
        cx.notify();
        self.exchange::<SttLoaded>(request, SLOW, cx, |this, answer, cx| {
            this.loading = false;
            match answer {
                Ok(_) => {}
                Err(error) => this.failed(&error, cx),
            }
            this.refresh(cx);
        });
    }

    /// Reads the recording at `path` on this computer and turns it into
    /// text with the loaded speech model, on the processor.
    pub fn transcribe(&mut self, path: &str, cx: &mut Context<'_, Self>) {
        let path = path.trim().to_owned();
        if path.is_empty() || self.reach != Reach::Ready || self.transcribing || self.loading {
            return;
        }
        let Some(loaded) = self.models.iter().find(|m| m.loaded).cloned() else {
            self.problem = Some(w::NEED_MODEL.to_owned());
            cx.notify();
            return;
        };
        let options = TranscribeOptions {
            engine: engine_of(&loaded.engine),
            device: Some(Device::Cpu),
            ..TranscribeOptions::dictation(&loaded.model)
        };
        self.transcribing = true;
        self.problem = None;
        self.heard = None;
        cx.notify();
        let read = cx
            .background_executor()
            .spawn(async move { read_recording(&path) });
        cx.spawn(async move |this, cx| {
            let bytes = read.await;
            let _ = this.update(cx, |this, cx| match bytes {
                Ok(bytes) => {
                    let Some(request) =
                        this.build(cx, |c, k| c.transcribe_raw(k, &bytes, &options))
                    else {
                        this.transcribing = false;
                        return;
                    };
                    this.exchange::<Transcription>(request, SLOW, cx, |this, answer, cx| {
                        this.transcribing = false;
                        match answer {
                            Ok(heard) => {
                                this.heard = Some(Heard {
                                    text: heard.text.trim().to_owned(),
                                    seconds: heard.duration,
                                    model: heard.model,
                                });
                            }
                            Err(error) => this.failed(&error, cx),
                        }
                    });
                }
                Err(problem) => {
                    this.transcribing = false;
                    this.problem = Some(problem.to_owned());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn build(
        &mut self,
        cx: &mut Context<'_, Self>,
        make: impl FnOnce(
            Client,
            &flinttrade_studio::key::ApiKey,
        ) -> Result<Request, client::BuildRefused>,
    ) -> Option<Request> {
        let runner = self.runner.read(cx);
        let client = Client::new(runner.address());
        match runner.key(Access::Full).map(|key| make(client, key)) {
            Some(Ok(request)) => Some(request),
            Some(Err(refused)) => {
                logbook::note(&format!("media: request not built: {refused:?}"));
                self.problem = Some(Problem::Forbidden.sentence());
                cx.notify();
                None
            }
            None => {
                self.problem = Some(Problem::NotConnected.sentence());
                cx.notify();
                None
            }
        }
    }

    /// Sends one request off the UI thread and reads its answer as `T`.
    fn exchange<T: DeserializeOwned + Send + 'static>(
        &mut self,
        request: Request,
        limits: Limits,
        cx: &mut Context<'_, Self>,
        then: impl FnOnce(&mut Self, Result<T, Exchange>, &mut Context<'_, Self>) + 'static,
    ) {
        let address = self.runner.read(cx).address();
        let answer = cx.background_executor().spawn(async move {
            match http::send_studio(&address, request, limits) {
                Ok(response) => {
                    client::read::<T>(response.status, &response.body).map_err(Exchange::Answer)
                }
                Err(failure) => Err(Exchange::Failure(failure)),
            }
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                then(this, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn failed(&mut self, error: &Exchange, cx: &mut Context<'_, Self>) {
        let problem = problem_of(error);
        if problem == Problem::KeyRefused {
            self.runner.update(cx, |runner, cx| runner.key_refused(cx));
        }
        self.problem = Some(problem.sentence());
    }
}

/// The engine Studio names, if it is one this client knows.
fn engine_of(name: &str) -> Option<SttEngine> {
    [
        SttEngine::Transformers,
        SttEngine::Gguf,
        SttEngine::Mtmd,
        SttEngine::Audiocpp,
    ]
    .into_iter()
    .find(|e| e.as_str() == name)
}

/// Reads the recording at `path`, refusing one over Studio's limit before
/// reading it.
fn read_recording(path: &str) -> Result<Vec<u8>, &'static str> {
    let limit = u64::try_from(audio::RAW_AUDIO_LIMIT).unwrap_or(u64::MAX);
    let size = std::fs::metadata(path).map_err(|_| w::UNREADABLE)?.len();
    if size > limit {
        return Err(w::TOO_LARGE);
    }
    if size == 0 {
        return Err(w::UNREADABLE);
    }
    let bytes = std::fs::read(path).map_err(|_| w::UNREADABLE)?;
    if bytes.len() > audio::RAW_AUDIO_LIMIT {
        return Err(w::TOO_LARGE);
    }
    Ok(bytes)
}

/// How an exchange failed.
#[derive(Debug)]
enum Exchange {
    /// Studio answered with an error, or an answer that cannot be read.
    Answer(AnswerError),
    /// No answer.
    Failure(Failure),
}

fn problem_of(error: &Exchange) -> Problem {
    match error {
        Exchange::Answer(AnswerError::Unauthorized) => Problem::KeyRefused,
        Exchange::Answer(AnswerError::Forbidden) => Problem::Forbidden,
        Exchange::Answer(
            AnswerError::NotFound(detail)
            | AnswerError::Refused { detail, .. }
            | AnswerError::Failed { detail, .. },
        ) => Problem::StudioSaid(detail.clone()),
        Exchange::Answer(AnswerError::Unreadable(_) | AnswerError::WrongModel { .. }) => {
            Problem::Unreadable
        }
        Exchange::Failure(Failure::NotRunning | Failure::Secure) => Problem::NoAnswer,
        Exchange::Failure(Failure::TimedOut) => Problem::TimedOut,
        Exchange::Failure(Failure::Broken(_)) => Problem::Unreadable,
        Exchange::Failure(Failure::TooLarge) => Problem::TooLarge,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn engines_read_back_from_studios_names() {
        assert_eq!(engine_of("gguf"), Some(SttEngine::Gguf));
        assert_eq!(engine_of("audiocpp"), Some(SttEngine::Audiocpp));
        assert_eq!(engine_of("newer"), None);
    }

    #[::core::prelude::v1::test]
    fn a_recording_over_studios_limit_is_refused_before_reading() {
        let dir = std::env::temp_dir().join(format!("flinttrade-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("empty.wav");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(read_recording(empty.to_str().unwrap()), Err(w::UNREADABLE));
        let note = dir.join("note.wav");
        std::fs::write(&note, b"RIFF").unwrap();
        assert_eq!(read_recording(note.to_str().unwrap()), Ok(b"RIFF".to_vec()));
        assert_eq!(
            read_recording(dir.join("missing.wav").to_str().unwrap()),
            Err(w::UNREADABLE)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn the_tab_loads_on_the_processor_and_never_deletes_or_generates() {
        let source = include_str!("media.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("Engine", "Link"),
            concat!("_del", "ete"),
            concat!("_clear", "("),
            concat!("Access::", "Inference"),
            concat!("Device::", "Gpu"),
            concat!("image_", "generate"),
            concat!("image_", "load"),
            concat!("video_", "generate"),
            concat!("video_", "load"),
            concat!("audio_", "run"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }
}
