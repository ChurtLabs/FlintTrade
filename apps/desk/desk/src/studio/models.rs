//! The Studio window's Models tab: a GGUF model's quantisations in Unsloth
//! Studio, whether each fits the graphics card, downloading one with its
//! progress, loading one for the Assistant, and llama.cpp's updates.
//!
//! [`ModelShelf`] is one entity the desk keeps beside the Assistant. It
//! asks Studio for a repo's quantisations (`GET /api/hub/gguf-variants`),
//! sizes each downloaded one at an 8,192-token context
//! (`GET /api/models/kv-cache-estimate`) and compares it with the card's
//! free memory, starts and follows a download (`POST /api/hub/download`,
//! then `download-status` and `gguf-download-progress` every two seconds),
//! cancels one, and loads one (`POST /api/inference/load`), after which the
//! Assistant's list is read again. Everything goes with the engine key.
//!
//! An llama.cpp update unloads the chat model and loads it again, so the
//! desk offers it only outside market hours and the half hour before (the
//! decision model's lock, `flinttrade_core::safety::decision_model`), and
//! never during a training run. Deleting models, other engines and gated
//! repos stay in Studio's own screens.
//!
//! What it never does: place, change or cancel an order.

use std::time::Duration;

use flinttrade_core::safety::decision_model as rules;
use flinttrade_core::session::Calendar;
use flinttrade_studio::api::{LoadRequest, LoadResponse};
use flinttrade_studio::client::{self, AnswerError, Client, Request};
use flinttrade_studio::engines::{LlamaAction, LlamaUpdateStatus};
use flinttrade_studio::hub::{
    CancelDownload, DownloadProgress, DownloadRequest, DownloadStarted, DownloadStatus, Quants,
};
use flinttrade_studio::key::Access;
use flinttrade_studio::models::{self as fitting, KvEstimate, KvQuery};
use flinttrade_view::assistant::{Problem, Reach};
use flinttrade_view::models::{Fit, Job, LlamaInfo, QuantInfo, ShelfState};
use flinttrade_view::words::models as w;
use gpui_kit::*;
use serde::de::DeserializeOwned;

use super::StudioRunner;
use super::chat::Conversation;
use super::train::Training;
use crate::engine::http::{self, Failure, Limits};
use crate::engine::now_ist;
use crate::logbook;

/// Reads and starting a download.
const QUICK: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(30),
    body: 4 << 20,
};

/// Loading a model.
const LOAD: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(30 * 60),
    body: 1 << 20,
};

/// How often a download is read.
const WATCH_EVERY: Duration = Duration::from_secs(2);

/// How often a running llama.cpp update is read.
const UPDATE_EVERY: Duration = Duration::from_secs(5);

/// The context a downloaded quantisation is sized at.
const FIT_CONTEXT: u64 = 8192;

const GB: f64 = 1_000_000_000.0;

/// The Models tab's state.
pub struct ModelShelf {
    runner: Entity<StudioRunner>,
    assistant: Entity<Conversation>,
    training: Entity<Training>,
    repo: Option<String>,
    quants: Option<Quants>,
    /// The fit of each downloaded quantisation, from Studio's estimate.
    sized: Vec<(String, KvEstimate)>,
    llama: Option<LlamaUpdateStatus>,
    job: Job,
    /// The running download's generation, for a cancel that cannot stop a
    /// newer one.
    generation: Option<u64>,
    reading: bool,
    problem: Option<String>,
    reach: Reach,
    _subs: Vec<Subscription>,
}

impl ModelShelf {
    /// The tab on `runner`'s Studio.
    pub fn new(
        runner: Entity<StudioRunner>,
        assistant: Entity<Conversation>,
        training: Entity<Training>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subs = vec![
            cx.observe(&runner, |this, runner, cx| {
                let reach = runner.read(cx).reach();
                this.follow(reach, cx);
            }),
            cx.observe(&assistant, |_, _, cx| cx.notify()),
            cx.observe(&training, |_, _, cx| cx.notify()),
        ];
        let reach = runner.read(cx).reach();
        Self {
            runner,
            assistant,
            training,
            repo: None,
            quants: None,
            sized: Vec::new(),
            llama: None,
            job: Job::Idle,
            generation: None,
            reading: false,
            problem: None,
            reach,
            _subs: subs,
        }
    }

    fn follow(&mut self, reach: Reach, cx: &mut Context<'_, Self>) {
        if reach == self.reach {
            return;
        }
        let was = self.reach;
        self.reach = reach;
        match reach {
            Reach::Ready if was != Reach::Ready => {
                self.problem = None;
                self.read_llama(cx);
            }
            Reach::NotConnected => {
                // The next Studio may be another one.
                self.quants = None;
                self.sized.clear();
                self.llama = None;
                self.job = Job::Idle;
            }
            _ => {}
        }
        cx.notify();
    }

    /// The repo shown.
    pub fn repo(&self) -> Option<&str> {
        self.repo.as_deref()
    }

    /// The problem to show, a whole sentence.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// The quantisations, as the view takes them.
    pub fn quants(&self, cx: &App) -> Vec<QuantInfo> {
        let Some(quants) = &self.quants else {
            return Vec::new();
        };
        let free = self.free_gpu_gb(cx);
        let loaded: Vec<String> = self
            .assistant
            .read(cx)
            .models()
            .iter()
            .filter(|m| m.loaded)
            .map(|m| m.id.clone())
            .collect();
        quants
            .variants
            .iter()
            .map(|q| {
                let fit = self
                    .sized
                    .iter()
                    .find(|(quant, _)| *quant == q.quant)
                    .map_or_else(
                        || guess_fit(q.estimated_resident_gb, free),
                        |(_, estimate)| fit_of(estimate, free),
                    );
                QuantInfo {
                    quant: q.quant.clone(),
                    size_bytes: q.size_bytes,
                    downloaded: q.downloaded,
                    partial: q.partial,
                    loaded: loaded
                        .iter()
                        .any(|id| *id == format!("{}:{}", quants.repo_id, q.quant))
                        || (loaded.contains(&quants.repo_id)
                            && quants.default_variant.as_deref() == Some(q.quant.as_str())),
                    fit,
                }
            })
            .collect()
    }

    /// Everything the rows, lines and buttons go by.
    pub fn state(&self, cx: &App) -> ShelfState {
        let locked =
            rules::switch_allowed(&Calendar::default(), &rules::SWITCH_LOCK_VENUES, now_ist())
                .is_err();
        ShelfState {
            connected: self.reach == Reach::Ready,
            repo: self.repo.clone(),
            reading: self.reading,
            job: self.job.clone(),
            free_gpu_gb: self.free_gpu_gb(cx),
            llama: self.llama.as_ref().map(|s| LlamaInfo {
                installed: s.installed_tag.clone(),
                latest: s.latest_tag.clone(),
                update_available: s.update_available,
                running: s.job.state == "running",
            }),
            update_locked: locked,
            training: self.training.read(cx).status().phase.is_running(),
        }
    }

    fn free_gpu_gb(&self, cx: &App) -> Option<f64> {
        let reading = self.runner.read(cx).status().reading?;
        let card = reading.gpus.first()?;
        Some((card.total_gb? - card.used_gb?).max(0.0))
    }

    /// Asks Studio for `repo`'s quantisations, then sizes the downloaded
    /// ones.
    pub fn show(&mut self, repo: &str, cx: &mut Context<'_, Self>) {
        let repo = repo.trim().to_owned();
        if repo.is_empty() || self.reach != Reach::Ready || self.reading {
            return;
        }
        let Some(request) = self.build(cx, |c, k| c.hub_gguf_variants(k, &repo, false)) else {
            return;
        };
        if self.repo.as_deref() != Some(repo.as_str()) {
            self.sized.clear();
        }
        self.repo = Some(repo);
        self.reading = true;
        self.problem = None;
        cx.notify();
        self.exchange::<Quants>(request, QUICK, cx, |this, answer, cx| {
            this.reading = false;
            match answer {
                Ok(quants) => {
                    this.size_downloaded(&quants, cx);
                    this.quants = Some(quants);
                }
                Err(error) => this.failed(&error, cx),
            }
        });
    }

    /// Reads the repo shown and llama.cpp again.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(repo) = self.repo.clone() {
            self.show(&repo, cx);
        }
        self.read_llama(cx);
    }

    fn size_downloaded(&mut self, quants: &Quants, cx: &mut Context<'_, Self>) {
        for quant in quants.variants.iter().filter(|q| q.downloaded) {
            let ask = KvQuery {
                repo_id: quants.repo_id.clone(),
                quant: quant.quant.clone(),
                n_ctx: Some(FIT_CONTEXT),
                n_parallel: Some(1),
                ..KvQuery::default()
            };
            let Some(request) = self.build(cx, |c, k| c.kv_cache_estimate(k, &ask)) else {
                return;
            };
            let name = quant.quant.clone();
            self.exchange::<KvEstimate>(request, QUICK, cx, move |this, answer, _| {
                if let Ok(estimate) = answer {
                    this.sized.retain(|(q, _)| *q != name);
                    this.sized.push((name, estimate));
                }
            });
        }
    }

    /// Starts downloading `quant` of the repo shown.
    pub fn download(&mut self, quant: &str, cx: &mut Context<'_, Self>) {
        let (Some(repo), Job::Idle) = (self.repo.clone(), &self.job) else {
            return;
        };
        let total = self
            .quants
            .as_ref()
            .and_then(|q| q.find(quant))
            .map_or(0, |q| q.download_size_bytes);
        let download = DownloadRequest {
            repo_id: repo,
            gguf_variant: Some(quant.to_owned()),
            ..DownloadRequest::default()
        };
        let Some(request) = self.build(cx, |c, k| c.hub_download(k, &download)) else {
            return;
        };
        logbook::note(&format!("models: download of {quant} sent to Studio"));
        self.job = Job::Downloading {
            quant: quant.to_owned(),
            fraction: None,
            total_bytes: total,
        };
        self.problem = None;
        cx.notify();
        self.exchange::<DownloadStarted>(request, QUICK, cx, |this, answer, cx| match answer {
            Ok(started) if started.accepted => {
                this.generation = Some(started.generation);
                this.watch(cx);
            }
            Ok(_) => {
                this.job = Job::Idle;
                this.problem = Some(w::NOT_ACCEPTED.to_owned());
            }
            Err(error) => {
                this.job = Job::Idle;
                this.failed(&error, cx);
            }
        });
    }

    /// Reads the download's state and bytes until it ends.
    fn watch(&mut self, cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_EVERY).await;
                let keep = this
                    .update(cx, |this, cx| {
                        this.read_download(cx);
                        matches!(this.job, Job::Downloading { .. } | Job::Cancelling { .. })
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    fn read_download(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(repo), Some(quant)) = (self.repo.clone(), self.job_quant()) else {
            return;
        };
        let total = match &self.job {
            Job::Downloading { total_bytes, .. } => *total_bytes,
            _ => 0,
        };
        if let Some(request) = self.build(cx, |c, k| c.hub_download_status(k, &repo, Some(&quant)))
        {
            self.exchange::<DownloadStatus>(request, QUICK, cx, |this, answer, cx| {
                match answer {
                    Ok(status) if status.state.is_over() => {
                        this.job = Job::Idle;
                        this.generation = None;
                        if let Some(error) = status.error {
                            this.problem = Some(error);
                        }
                        // The list says what is on disk now.
                        this.refresh(cx);
                    }
                    Ok(_) => {}
                    Err(error) => this.failed(&error, cx),
                }
            });
        }
        if let Some(request) = self.build(cx, |c, k| c.hub_gguf_progress(k, &repo, &quant, total)) {
            self.exchange::<DownloadProgress>(request, QUICK, cx, |this, answer, _| {
                if let (Ok(progress), Job::Downloading { fraction, .. }) = (answer, &mut this.job) {
                    *fraction = progress.fraction();
                }
            });
        }
    }

    fn job_quant(&self) -> Option<String> {
        match &self.job {
            Job::Downloading { quant, .. } | Job::Cancelling { quant } | Job::Loading { quant } => {
                Some(quant.clone())
            }
            Job::Idle => None,
        }
    }

    /// Cancels the running download.
    pub fn cancel(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(repo), Job::Downloading { quant, .. }) = (self.repo.clone(), self.job.clone())
        else {
            return;
        };
        let cancel = CancelDownload {
            repo_id: repo,
            gguf_variant: Some(quant.clone()),
            generation: self.generation,
        };
        let Some(request) = self.build(cx, |c, k| c.hub_download_cancel(k, &cancel)) else {
            return;
        };
        self.job = Job::Cancelling { quant };
        cx.notify();
        self.exchange::<flinttrade_studio::hub::CancelAnswer>(
            request,
            QUICK,
            cx,
            |this, answer, cx| {
                if let Err(error) = answer {
                    this.failed(&error, cx);
                }
            },
        );
    }

    /// Loads `quant` of the repo shown, for the Assistant.
    pub fn load(&mut self, quant: &str, cx: &mut Context<'_, Self>) {
        let (Some(repo), Job::Idle) = (self.repo.clone(), &self.job) else {
            return;
        };
        if self.training.read(cx).status().phase.is_running() {
            self.problem = Some(w::LOAD_TRAINING.to_owned());
            cx.notify();
            return;
        }
        let load = LoadRequest {
            model_path: repo,
            max_seq_length: 0,
            load_in_4bit: true,
            gguf_variant: Some(quant.to_owned()),
            ..LoadRequest::default()
        };
        let Some(request) = self.build(cx, |c, k| c.load(k, &load)) else {
            return;
        };
        logbook::note(&format!("models: load of {quant} sent to Studio"));
        self.job = Job::Loading {
            quant: quant.to_owned(),
        };
        self.problem = None;
        cx.notify();
        let address = self.runner.read(cx).address();
        let answer = cx.background_executor().spawn(async move {
            match http::send_studio(&address, request, LOAD) {
                Ok(response) => {
                    client::read_settled::<LoadResponse>(response.status, &response.body)
                        .map_err(Exchange::Answer)
                }
                Err(failure) => Err(Exchange::Failure(failure)),
            }
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.job = Job::Idle;
                match answer {
                    Ok(_) => {
                        // The Assistant's list shows the model loaded.
                        this.assistant.update(cx, |a, cx| a.refresh(cx));
                    }
                    Err(error) => this.failed(&error, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn read_llama(&mut self, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |c, k| c.llama_update_status(k, false)) else {
            return;
        };
        self.exchange::<LlamaUpdateStatus>(request, QUICK, cx, |this, answer, _| {
            if let Ok(status) = answer {
                this.llama = Some(status);
            }
        });
    }

    /// Updates llama.cpp in Studio, only when the view says it is live:
    /// outside market hours, with no training run and nothing else going.
    pub fn update_llama(&mut self, cx: &mut Context<'_, Self>) {
        if !flinttrade_view::models::shelf_buttons(&self.state(cx)).update_llama {
            return;
        }
        let Some(request) = self.build(cx, |c, k| c.llama_update(k)) else {
            return;
        };
        logbook::note("models: llama.cpp update sent to Studio");
        self.exchange::<LlamaAction>(request, QUICK, cx, |this, answer, cx| match answer {
            Ok(action) if action.started => {
                if let Some(status) = this.llama.as_mut() {
                    status.job = action.job;
                }
                this.follow_update(cx);
            }
            Ok(action) => {
                this.problem = Some(w::not_started(
                    action.reason.as_deref().unwrap_or("unknown"),
                ));
            }
            Err(error) => this.failed(&error, cx),
        });
    }

    fn follow_update(&mut self, cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(UPDATE_EVERY).await;
                let keep = this
                    .update(cx, |this, cx| {
                        this.read_llama(cx);
                        this.llama
                            .as_ref()
                            .is_some_and(|s| s.job.state == "running")
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.assistant.update(cx, |a, cx| a.refresh(cx));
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
                logbook::note(&format!("models: request not built: {refused:?}"));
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

/// The fit of a downloaded quantisation, from Studio's estimate.
fn fit_of(estimate: &KvEstimate, free_gb: Option<f64>) -> Fit {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let free = free_gb.map(|gb| (gb * GB) as u64);
    match fitting::fit(estimate, free) {
        fitting::Fit::Fits => Fit::Fits,
        fitting::Fit::PartlyOnProcessor => Fit::PartlyOnProcessor,
        fitting::Fit::TooBig => Fit::TooBig,
        fitting::Fit::Unknown => Fit::Unknown,
    }
}

/// The fit of a quantisation not yet downloaded, from Studio's own guess of
/// its memory: no floor is known, so a guess over the room is "partly on
/// the processor" up to twice the room, and too big beyond.
fn guess_fit(resident_gb: Option<f64>, free_gb: Option<f64>) -> Fit {
    let (Some(need), Some(free)) = (resident_gb, free_gb) else {
        return Fit::Unknown;
    };
    let room = free * fitting::FIT_SHARE;
    if need <= room {
        Fit::Fits
    } else if need <= room * 2.0 {
        Fit::PartlyOnProcessor
    } else {
        Fit::TooBig
    }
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
    fn a_quantisation_not_downloaded_is_judged_by_studios_guess() {
        assert_eq!(guess_fit(Some(3.1), Some(7.1)), Fit::Fits);
        assert_eq!(guess_fit(Some(8.0), Some(7.1)), Fit::PartlyOnProcessor);
        assert_eq!(guess_fit(Some(16.0), Some(7.1)), Fit::TooBig);
        assert_eq!(guess_fit(None, Some(7.1)), Fit::Unknown);
        assert_eq!(guess_fit(Some(3.1), None), Fit::Unknown);
    }

    #[::core::prelude::v1::test]
    fn a_downloaded_quantisation_is_judged_by_studios_estimate() {
        let estimate = KvEstimate {
            gpu_bytes: Some(3_401_580_544),
            gpu_floor_bytes: Some(1_610_612_736),
            ..KvEstimate::default()
        };
        assert_eq!(fit_of(&estimate, Some(7.1)), Fit::Fits);
        assert_eq!(fit_of(&estimate, Some(3.0)), Fit::PartlyOnProcessor);
        assert_eq!(fit_of(&KvEstimate::default(), Some(7.1)), Fit::Unknown);
    }

    #[::core::prelude::v1::test]
    fn the_shelf_reaches_no_engine_route_and_never_deletes() {
        let source = include_str!("models.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("Engine", "Link"),
            concat!("delete", "_cached"),
            concat!("local", "_delete"),
            concat!("engine", "_install"),
            concat!("wsl", "_remove"),
            concat!("Access::", "Inference"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }
}
