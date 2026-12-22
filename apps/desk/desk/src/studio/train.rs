//! Training in Studio: the Studio window's Train tab drives this.
//!
//! [`Training`] is one entity the desk keeps for its whole run, beside the
//! [`StudioRunner`] and the Assistant's conversation. Its steps, all sent
//! with the engine key ([`Access::Full`]), which is FlintTrade's own guard
//! (Studio has no scopes at the pinned commit):
//!
//! 1. Start reads the dataset file on this computer, refuses one over
//!    Studio's upload limit, and copies it into Studio with
//!    `POST /api/hub/datasets/upload`, the route Studio's own screens use.
//! 2. It starts the run with `POST /api/train/start`, under a fresh start
//!    request id. When that answer is lost, it asks
//!    `GET /api/train/start-requests/{id}` what became of it rather than
//!    starting a second run, then acknowledges the request.
//! 3. It follows the run on `POST /api/train/progress`, a stream of named
//!    events, opening it again from the last event id when it breaks off,
//!    and reads the status and the GPU every few seconds while the run goes.
//! 4. Stop asks Studio to stop that job at its next safe step and keep what
//!    it learnt.
//! 5. The datasets Studio already holds (`GET /api/hub/datasets/local`)
//!    are listed; one can be trained on without uploading again, and an
//!    upload can be deleted (`DELETE /api/hub/datasets/local/upload`).
//! 6. A past run can be resumed (`GET /api/train/runs/{id}`, then a start
//!    with its saved settings and `resume_from_checkpoint`), deleted from
//!    Studio's list with its files kept, or exported as a Q4_K_M GGUF file
//!    (`GET /api/models/checkpoints`, then `POST /api/export/run`, with
//!    `GET /api/export/status` read every few seconds until it ends).
//!
//! A start, a resume and an export unload or load models in Studio, so the
//! decision model may be unloaded: none of them begins in market hours and
//! the half hour before (the decision model's lock,
//! `flinttrade_core::safety::decision_model`), as for llama.cpp updates.
//!
//! The Laya sidecar is not touched: this drives Studio only. Nothing here
//! places, changes or cancels an order or talks to the engine. Keys and the
//! dataset's bytes are never logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flinttrade_core::safety::decision_model as rules;
use flinttrade_core::session::Calendar;
use flinttrade_studio::api::{
    self as wire, Acknowledged, StartRequestState, StartStatus, StopRequest, StopResponse,
    TrainingJobResponse, TrainingMetrics, TrainingRunList, TrainingStartRequest,
    TrainingStartRequestStatus, TrainingStatus, TrainingType, UploadedDataset, defaults,
};
use flinttrade_studio::client::{self, AnswerError, Client, Request};
use flinttrade_studio::datasets::{DatasetDeleted, LocalDatasets};
use flinttrade_studio::export::{
    CheckpointList, ExportPhase, ExportRun, ExportRunRequest, ExportStatus, GgufExport,
    LoadCheckpoint, Target,
};
use flinttrade_studio::key::Access;
use flinttrade_studio::progress::{ProgressEvent, ProgressReader};
use flinttrade_studio::training::{RunDeleted, TrainingRunDetail};
use flinttrade_view::system::engine_time;
use flinttrade_view::training::{
    Activity, Checked, ExportJob, ExportStage, Form, Gpu, Hardware, Method, Phase, Problem,
    Progress, Reach, RunInfo, RunStatus, StudioDataset, TrainStatus, check_form,
};
use flinttrade_view::words::training as w;
use gpui_kit::*;

use super::StudioRunner;
use super::stream::{self, Ended, StreamFailure, StreamLimits};
use crate::engine::http::{self, Failure, Limits};
use crate::engine::now_ist;
use crate::logbook;

/// Reads and Stop.
const QUICK: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(15),
    body: 1 << 20,
};

/// Copying the dataset into Studio.
const UPLOAD: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(10 * 60),
    body: 64 * 1024,
};

/// Starting: Studio checks the model before it answers.
const START: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(3 * 60),
    body: 64 * 1024,
};

/// An export: Studio answers only when every file is written.
const EXPORT: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(2 * 60 * 60),
    body: 1 << 20,
};

/// The quantisation the Export button writes: what an 8 GB card serves.
const EXPORT_QUANT: &str = "Q4_K_M";
/// How often an export's status is read while it goes.
const EXPORT_EVERY: Duration = Duration::from_secs(3);

/// How often the stream's events are shown.
const SHOW_EVERY: Duration = Duration::from_millis(250);
/// How often the status and the GPU are read while a run goes.
const WATCH_EVERY: Duration = Duration::from_secs(5);
/// How often a lost start is looked up, and how many times.
const LOOKUP_EVERY: Duration = Duration::from_secs(2);
const LOOKUPS: u32 = 15;
/// How many times a broken progress stream is opened again in a row.
const REOPENS: u32 = 5;
/// The past runs read.
const RUNS: u32 = 10;
/// The losses kept for the chart.
const MAX_LOSSES: usize = 4000;

/// What the progress stream's thread hands the UI.
#[derive(Default)]
struct Inbox {
    events: Vec<ProgressEvent>,
    last_event_id: Option<u64>,
    ended: Option<Result<Ended, StreamFailure>>,
}

/// The desk's training in Studio.
pub struct Training {
    runner: Entity<StudioRunner>,
    reach: Reach,
    activity: Activity,
    phase: Phase,
    message: Option<String>,
    problem: Option<Problem>,
    progress: Option<Progress>,
    losses: Vec<f64>,
    /// The step of the last loss kept, so a reopened stream adds none twice.
    last_step: i64,
    /// The job the tab follows.
    job: Option<String>,
    hardware: Option<Hardware>,
    runs: Vec<RunInfo>,
    /// The datasets Studio holds.
    datasets: Vec<StudioDataset>,
    /// The export of this session, and its op id.
    export: Option<(ExportJob, String)>,
    /// The progress stream's close flag.
    cancel: Option<Arc<AtomicBool>>,
    last_event_id: Option<u64>,
    reopens: u32,
    /// Whether the status and GPU are being read every few seconds.
    watching: bool,
    /// Bumped when the tab follows another job, so an older stream's events
    /// are thrown away.
    round: u64,
    _subs: Vec<Subscription>,
}

impl Training {
    /// Training on `runner`'s Studio. It reads Studio once the desk is
    /// connected.
    pub fn new(runner: Entity<StudioRunner>, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![cx.observe(&runner, |this, runner, cx| {
            let reach = runner.read(cx).reach();
            this.follow(reach, cx);
        })];
        let reach = runner.read(cx).reach();
        Self {
            runner,
            reach,
            activity: Activity::Idle,
            phase: Phase::Idle,
            message: None,
            problem: None,
            progress: None,
            losses: Vec::new(),
            last_step: -1,
            job: None,
            hardware: None,
            runs: Vec::new(),
            datasets: Vec::new(),
            export: None,
            cancel: None,
            last_event_id: None,
            reopens: 0,
            watching: false,
            round: 0,
            _subs: subs,
        }
    }

    /// Everything the status line and the buttons go by.
    pub fn status(&self) -> TrainStatus {
        TrainStatus {
            reach: self.reach,
            activity: self.activity,
            phase: self.phase,
            message: self.message.clone(),
            progress: self.progress,
            problem: self.problem.clone(),
            locked: locked(),
        }
    }

    /// The datasets Studio holds.
    pub fn datasets(&self) -> &[StudioDataset] {
        &self.datasets
    }

    /// The export of this session.
    pub fn export(&self) -> Option<&ExportJob> {
        self.export.as_ref().map(|(job, _)| job)
    }

    /// Whether an export is going.
    pub fn exporting(&self) -> bool {
        self.export().is_some_and(|job| !job.stage.is_over())
    }

    fn actions(&self, run_id: &str) -> flinttrade_view::training::RunActions {
        self.runs
            .iter()
            .find(|r| r.id == run_id)
            .map(|r| flinttrade_view::training::run_actions(&self.status(), r, self.exporting()))
            .unwrap_or_default()
    }

    /// The run's losses, oldest first.
    pub fn losses(&self) -> &[f64] {
        &self.losses
    }

    /// The GPU, as Studio read it last.
    pub const fn hardware(&self) -> Option<&Hardware> {
        self.hardware.as_ref()
    }

    /// The last runs, newest first.
    pub fn runs(&self) -> &[RunInfo] {
        &self.runs
    }

    fn follow(&mut self, reach: Reach, cx: &mut Context<'_, Self>) {
        if reach == self.reach {
            return;
        }
        let was = self.reach;
        self.reach = reach;
        match reach {
            Reach::Ready => {
                if was != Reach::Ready {
                    self.problem = None;
                    self.refresh(cx);
                }
            }
            Reach::NotConnected => {
                // Without the key the desk cannot follow a run; Studio
                // keeps it going.
                self.close_stream();
                self.activity = Activity::Idle;
                if self.phase.is_running() {
                    self.phase = Phase::Idle;
                }
                self.hardware = None;
            }
            Reach::Connecting => {}
        }
        cx.notify();
    }

    /// Reads the run, the GPU and the past runs again, and follows a run
    /// that is going.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready {
            return;
        }
        self.read_status(cx);
        self.read_hardware(cx);
        self.read_runs(cx);
        self.read_datasets(cx);
    }

    fn read_datasets(&mut self, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.dataset_local(key)) else {
            return;
        };
        self.exchange::<LocalDatasets>(request, QUICK, cx, |this, answer, _| {
            if let Ok(list) = answer {
                this.datasets = list
                    .datasets
                    .into_iter()
                    .map(|d| StudioDataset {
                        upload: d.is_upload(),
                        id: d.id,
                        label: d.label,
                        path: d.path,
                        rows: d.rows,
                    })
                    .collect();
            }
        });
    }

    /// Deletes an uploaded dataset from Studio.
    pub fn delete_dataset(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let upload = self.datasets.iter().any(|d| d.id == id && d.upload);
        if !upload || !flinttrade_view::training::buttons(&self.status()).edit {
            return;
        }
        let Some(request) = self.build(cx, |client, key| client.dataset_upload_delete(key, id))
        else {
            return;
        };
        self.activity = Activity::Deleting;
        self.problem = None;
        self.exchange::<DatasetDeleted>(request, QUICK, cx, |this, answer, cx| {
            this.activity = Activity::Idle;
            if let Err(problem) = answer {
                this.refused(problem, cx);
            }
            this.read_datasets(cx);
        });
    }

    /// Takes a past run off Studio's list; its files stay.
    pub fn delete_run(&mut self, run_id: &str, cx: &mut Context<'_, Self>) {
        if !self.actions(run_id).delete {
            return;
        }
        let Some(request) = self.build(cx, |client, key| {
            client.train_run_delete(key, run_id, false)
        }) else {
            return;
        };
        self.activity = Activity::Deleting;
        self.problem = None;
        self.exchange::<RunDeleted>(request, QUICK, cx, |this, answer, cx| {
            this.activity = Activity::Idle;
            if let Err(problem) = answer {
                this.refused(problem, cx);
            }
            this.read_runs(cx);
        });
    }

    /// Goes on from where a past run stopped: reads its saved settings and
    /// starts again from its folder, as a new run.
    pub fn resume(&mut self, run_id: &str, cx: &mut Context<'_, Self>) {
        if !self.actions(run_id).resume {
            return;
        }
        let Some(request) = self.build(cx, |client, key| client.train_run(key, run_id)) else {
            return;
        };
        self.activity = Activity::Resuming;
        self.problem = None;
        cx.notify();
        self.exchange::<TrainingRunDetail>(request, QUICK, cx, |this, answer, cx| match answer {
            Ok(detail) => this.send_resume(&detail, cx),
            Err(problem) => {
                this.activity = Activity::Idle;
                this.refused(problem, cx);
            }
        });
    }

    fn send_resume(&mut self, detail: &TrainingRunDetail, cx: &mut Context<'_, Self>) {
        // The lock is read again: the run's settings took a moment.
        if locked() {
            self.activity = Activity::Idle;
            return;
        }
        let id = new_request_id();
        let Some(request) = self.build(cx, |client, key| {
            client.train_resume(key, detail, &id, None)
        }) else {
            self.activity = Activity::Idle;
            return;
        };
        logbook::note("training: resume sent to Studio");
        self.send_start_request(id, request, cx);
    }

    /// Exports a past run as one Q4_K_M GGUF file in Studio's exports
    /// folder: finds the run's final checkpoint, then asks Studio to load,
    /// write and free in one call, reading the status meanwhile.
    pub fn export_gguf(&mut self, run_id: &str, cx: &mut Context<'_, Self>) {
        if !self.actions(run_id).export {
            return;
        }
        let Some(request) = self.build(cx, |client, key| client.models_checkpoints(key)) else {
            return;
        };
        let op_id = format!("flinttrade-export-{}", nanos());
        self.export = Some((
            ExportJob {
                run: run_id.to_owned(),
                stage: ExportStage::Asking,
                done: 0,
                total: 1,
                folders: Vec::new(),
                error: None,
            },
            op_id.clone(),
        ));
        self.problem = None;
        let run = run_id.to_owned();
        self.exchange::<CheckpointList>(request, QUICK, cx, move |this, answer, cx| match answer {
            Ok(list) => {
                let found = list.run(&run).and_then(|r| {
                    r.checkpoints
                        .iter()
                        .find(|c| c.display_name == r.name)
                        .or_else(|| r.checkpoints.first())
                        .map(|c| c.path.clone())
                });
                match found {
                    Some(path) => this.send_export(&run, path, op_id, cx),
                    None => this.export_failed(Some(w::NO_CHECKPOINT.to_owned())),
                }
            }
            Err(problem) => {
                this.export_failed(None);
                this.refused(problem, cx);
            }
        });
    }

    fn send_export(&mut self, run: &str, path: String, op_id: String, cx: &mut Context<'_, Self>) {
        if locked() {
            self.export = None;
            return;
        }
        let export = ExportRunRequest {
            op_id: op_id.clone(),
            load: LoadCheckpoint {
                checkpoint_path: path,
                max_seq_length: None,
                load_in_4bit: None,
                op_id: None,
            },
            merged: Vec::new(),
            gguf: Some(GgufExport {
                target: Target {
                    save_directory: format!("{run}-gguf"),
                    ..Target::default()
                },
                quantization_method: vec![EXPORT_QUANT.to_owned()],
            }),
            lora: None,
        };
        let Some(request) = self.build(cx, |client, key| client.export_run(key, &export, None))
        else {
            self.export_failed(None);
            return;
        };
        logbook::note("training: export sent to Studio");
        if let Some((job, _)) = self.export.as_mut() {
            job.stage = ExportStage::Loading;
        }
        self.follow_export(op_id.clone(), cx);
        self.exchange::<ExportRun>(request, EXPORT, cx, move |this, answer, cx| match answer {
            Ok(run) => this.take_export(&op_id, &run),
            // A lost answer is not a failed export: the status reads go on.
            Err(Problem::TimedOut | Problem::Unreadable | Problem::TooLarge) => {}
            Err(problem) => {
                this.export_failed(None);
                this.refused(problem, cx);
            }
        });
    }

    /// Reads the export's status every few seconds until it ends.
    fn follow_export(&mut self, op_id: String, cx: &mut Context<'_, Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EXPORT_EVERY).await;
                let going = this.update(cx, |this, cx| {
                    let going = this.reach == Reach::Ready
                        && this
                            .export
                            .as_ref()
                            .is_some_and(|(job, id)| *id == op_id && !job.stage.is_over());
                    if going {
                        this.read_export(&op_id, cx);
                    }
                    going
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn read_export(&mut self, op_id: &str, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.export_status(key, Some(op_id)))
        else {
            return;
        };
        let op_id = op_id.to_owned();
        self.exchange::<ExportStatus>(request, QUICK, cx, move |this, answer, _| {
            if let Ok(status) = answer
                && let Some(run) = status.run.filter(|r| r.id == op_id)
            {
                this.take_export(&op_id, &run);
            }
        });
    }

    fn take_export(&mut self, op_id: &str, run: &ExportRun) {
        let Some((job, id)) = self.export.as_mut() else {
            return;
        };
        if id != op_id || job.stage.is_over() {
            return;
        }
        job.stage = match run.phase {
            ExportPhase::Loading | ExportPhase::Unknown => ExportStage::Loading,
            ExportPhase::Exporting => ExportStage::Exporting,
            ExportPhase::Success => ExportStage::Done,
            ExportPhase::Error => ExportStage::Failed,
            ExportPhase::Cancelled => ExportStage::Cancelled,
        };
        job.done = run.steps_done;
        job.total = run.steps_total.max(1);
        job.folders = run.output_paths().into_iter().map(folder_name).collect();
        job.error.clone_from(&run.error);
    }

    fn export_failed(&mut self, error: Option<String>) {
        if let Some((job, _)) = self.export.as_mut() {
            job.stage = ExportStage::Failed;
            job.error = error;
        }
    }

    /// Asks Studio to stop this session's export, and only it.
    pub fn cancel_export(&mut self, cx: &mut Context<'_, Self>) {
        let Some(op_id) = self
            .export
            .as_ref()
            .filter(|(job, _)| !job.stage.is_over())
            .map(|(_, id)| id.clone())
        else {
            return;
        };
        let Some(request) = self.build(cx, |client, key| client.export_cancel(key, &op_id)) else {
            return;
        };
        logbook::note("training: export cancel sent to Studio");
        self.exchange::<flinttrade_studio::export::ExportAnswer>(
            request,
            QUICK,
            cx,
            move |this, answer, cx| match answer {
                Ok(_) => this.read_export(&op_id, cx),
                Err(problem) => this.refused(problem, cx),
            },
        );
    }

    fn read_status(&mut self, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.train_status(key)) else {
            return;
        };
        self.exchange::<TrainingStatus>(request, QUICK, cx, |this, answer, cx| match answer {
            Ok(status) => this.take_status(status, cx),
            Err(problem) => this.refused(problem, cx),
        });
    }

    fn take_status(&mut self, status: TrainingStatus, cx: &mut Context<'_, Self>) {
        let phase = phase_of(status.phase);
        let was_running = self.phase.is_running();
        self.phase = phase;
        self.message = Some(match (&status.error, phase) {
            (Some(error), Phase::Error) if !error.trim().is_empty() => error.clone(),
            _ => status.message.clone(),
        });
        if !status.job_id.is_empty() && self.job.as_deref() != Some(status.job_id.as_str()) {
            // A run the tab did not start, or one from before the desk
            // opened: follow it from the start.
            self.follow_job(status.job_id.clone());
            self.read_metrics(cx);
        }
        if phase.is_running() {
            if self.cancel.is_none() {
                self.open_stream(cx);
            }
            self.watch(cx);
        } else if was_running {
            self.close_stream();
            self.read_runs(cx);
            self.read_metrics(cx);
        }
    }

    fn follow_job(&mut self, job: String) {
        self.close_stream();
        self.round += 1;
        self.job = Some(job);
        self.losses.clear();
        self.last_step = -1;
        self.progress = None;
        self.last_event_id = None;
        self.reopens = 0;
    }

    fn read_metrics(&mut self, cx: &mut Context<'_, Self>) {
        let Some(job) = self.job.clone() else {
            return;
        };
        let Some(request) = self.build(cx, |client, key| client.train_metrics(key, Some(&job)))
        else {
            return;
        };
        let round = self.round;
        self.exchange::<TrainingMetrics>(request, QUICK, cx, move |this, answer, _| {
            if this.round != round {
                return;
            }
            // 409 means a newer run took over; the status read follows it.
            if let Ok(metrics) = answer
                && !metrics.job_id.is_empty()
                && metrics.loss_history.len() >= this.losses.len()
            {
                this.losses = metrics.loss_history;
                trim(&mut this.losses);
                this.last_step = metrics
                    .step_history
                    .last()
                    .and_then(|s| i64::try_from(*s).ok())
                    .unwrap_or(this.last_step);
            }
        });
    }

    fn read_hardware(&mut self, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.train_hardware(key)) else {
            return;
        };
        self.exchange::<wire::Hardware>(request, QUICK, cx, |this, answer, _| {
            if let Ok(hardware) = answer {
                this.hardware = Some(hardware_of(hardware));
            }
        });
    }

    fn read_runs(&mut self, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.train_runs(key, RUNS, 0)) else {
            return;
        };
        self.exchange::<TrainingRunList>(request, QUICK, cx, |this, answer, _| {
            if let Ok(list) = answer {
                this.runs = list.runs.into_iter().map(run_of).collect();
            }
        });
    }

    /// Reads the status and the GPU every few seconds while a run goes.
    fn watch(&mut self, cx: &mut Context<'_, Self>) {
        if self.watching {
            return;
        }
        self.watching = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WATCH_EVERY).await;
                let going = this.update(cx, |this, cx| {
                    let going = this.reach == Reach::Ready && this.phase.is_running();
                    if going {
                        this.read_status(cx);
                        this.read_hardware(cx);
                    } else {
                        this.watching = false;
                    }
                    going
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Checks `form`, copies its dataset into Studio and starts the run.
    pub fn start(&mut self, form: &Form, cx: &mut Context<'_, Self>) {
        let buttons = flinttrade_view::training::buttons(&self.status());
        if !buttons.start {
            return;
        }
        let checked = match check_form(form) {
            Ok(checked) => checked,
            Err(problem) => {
                self.problem = Some(Problem::Form(problem));
                cx.notify();
                return;
            }
        };
        self.problem = None;
        if checked.stored {
            let stored = checked.dataset.clone();
            self.send_start(&checked, stored, cx);
            cx.notify();
            return;
        }
        self.activity = Activity::Uploading;
        cx.notify();
        let path = checked.dataset.clone();
        let read = cx
            .background_executor()
            .spawn(async move { read_dataset(&path) });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((name, bytes)) => this.upload(checked, &name, &bytes, cx),
                    Err(problem) => {
                        this.activity = Activity::Idle;
                        this.problem = Some(problem);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn upload(&mut self, checked: Checked, name: &str, bytes: &[u8], cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.dataset_upload(key, name, bytes))
        else {
            self.activity = Activity::Idle;
            return;
        };
        self.exchange::<UploadedDataset>(
            request,
            UPLOAD,
            cx,
            move |this, answer, cx| match answer {
                Ok(uploaded) => this.send_start(&checked, uploaded.stored_path, cx),
                Err(problem) => {
                    this.activity = Activity::Idle;
                    this.refused(problem, cx);
                }
            },
        );
    }

    fn send_start(&mut self, checked: &Checked, stored_path: String, cx: &mut Context<'_, Self>) {
        let start = start_request(checked, stored_path, &new_request_id());
        let id = start.start_request_id.clone();
        let Some(request) = self.build(cx, |client, key| client.train_start(key, &start)) else {
            self.activity = Activity::Idle;
            return;
        };
        logbook::note("training: start sent to Studio");
        self.send_start_request(id, request, cx);
    }

    /// Sends a start (or a resume) and follows what it becomes.
    fn send_start_request(&mut self, id: String, request: Request, cx: &mut Context<'_, Self>) {
        self.activity = Activity::Starting;
        self.exchange::<TrainingJobResponse>(request, START, cx, move |this, answer, cx| {
            match answer {
                Ok(job) => this.started(&id, job, cx),
                // The answer was lost, not refused: ask what became of it.
                Err(Problem::TimedOut | Problem::Unreadable | Problem::TooLarge) => {
                    this.look_up(id, LOOKUPS, cx);
                }
                Err(problem) => {
                    this.activity = Activity::Idle;
                    this.refused(problem, cx);
                }
            }
        });
    }

    fn started(&mut self, id: &str, job: TrainingJobResponse, cx: &mut Context<'_, Self>) {
        self.activity = Activity::Idle;
        self.acknowledge(id, cx);
        // Studio refuses a start (a busy GPU, for one) with HTTP 200: the
        // status says so, not the HTTP code.
        if let Some(detail) = job.refusal() {
            self.problem = Some(Problem::StudioSaid(detail.to_owned()));
            return;
        }
        self.follow_job(job.job_id);
        self.phase = Phase::LoadingModel;
        self.message = Some(job.message);
        self.open_stream(cx);
        self.watch(cx);
        self.read_runs(cx);
    }

    /// Asks Studio what became of the start `id`, every few seconds while it
    /// is still pending.
    fn look_up(&mut self, id: String, tries: u32, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.train_start_request(key, &id))
        else {
            self.activity = Activity::Idle;
            return;
        };
        self.exchange::<TrainingStartRequestStatus>(request, QUICK, cx, move |this, answer, cx| {
            match answer {
                Ok(found) => match found.state {
                    StartRequestState::Accepted if !found.job_id.is_empty() => {
                        let job = TrainingJobResponse {
                            job_id: found.job_id,
                            status: StartStatus::Pending,
                            message: found.message,
                            error: None,
                            error_code: None,
                        };
                        this.started(&id, job, cx);
                    }
                    StartRequestState::Rejected | StartRequestState::Accepted => {
                        this.activity = Activity::Idle;
                        this.acknowledge(&id, cx);
                        this.problem =
                            Some(Problem::StudioSaid(found.error.unwrap_or(found.message)));
                    }
                    // A state a newer Studio adds is asked about again, never
                    // sent again.
                    StartRequestState::Pending | StartRequestState::Unknown if tries > 1 => {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(LOOKUP_EVERY).await;
                            let _ = this.update(cx, |this, cx| this.look_up(id, tries - 1, cx));
                        })
                        .detach();
                    }
                    StartRequestState::Pending | StartRequestState::Unknown => {
                        this.activity = Activity::Idle;
                        this.problem = Some(Problem::TimedOut);
                        this.read_status(cx);
                    }
                },
                // 404: Studio never took it, so nothing runs.
                Err(problem) => {
                    this.activity = Activity::Idle;
                    this.refused(problem, cx);
                }
            }
        });
    }

    /// Tells Studio the tab has the start's outcome, so it forgets it. A
    /// refusal changes nothing for the run.
    fn acknowledge(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Some(request) = self.build(cx, |client, key| client.train_acknowledge(key, id)) else {
            return;
        };
        self.exchange::<Acknowledged>(request, QUICK, cx, |_, answer, _| {
            if let Err(problem) = answer {
                logbook::note(&format!("training: acknowledge refused: {problem:?}"));
            }
        });
    }

    /// Asks Studio to stop the run at its next safe step and keep what it
    /// learnt.
    pub fn stop(&mut self, cx: &mut Context<'_, Self>) {
        let buttons = flinttrade_view::training::buttons(&self.status());
        if !buttons.stop {
            return;
        }
        let Some(job) = self.job.clone() else {
            return;
        };
        let stop = StopRequest {
            expected_job_id: job,
            save: true,
        };
        let Some(request) = self.build(cx, |client, key| client.train_stop(key, &stop)) else {
            return;
        };
        self.activity = Activity::Stopping;
        self.problem = None;
        cx.notify();
        self.exchange::<StopResponse>(request, QUICK, cx, |this, answer, cx| {
            this.activity = Activity::Idle;
            match answer {
                Ok(stopped) => this.message = Some(stopped.message),
                Err(problem) => this.refused(problem, cx),
            }
            this.read_status(cx);
        });
    }

    /// Opens the progress stream of the job the tab follows, in its own
    /// thread, from the last event id when it is opened again.
    fn open_stream(&mut self, cx: &mut Context<'_, Self>) {
        let Some(job) = self.job.clone() else {
            return;
        };
        let last = self.last_event_id;
        let Some(request) = self.build(cx, |client, key| client.train_progress(key, &job, last))
        else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        let address = self.runner.read(cx).address();
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let filled = Arc::clone(&inbox);
        let started = std::thread::Builder::new()
            .name("training-progress".to_owned())
            .spawn(move || {
                let mut reader = ProgressReader::new();
                let ended = stream::stream_with(
                    &address,
                    request,
                    StreamLimits::TRAINING,
                    &cancel,
                    &mut reader,
                    |events| {
                        filled
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .events
                            .extend(events);
                    },
                );
                let mut inbox = filled.lock().unwrap_or_else(PoisonError::into_inner);
                inbox.last_event_id = reader.last_event_id();
                inbox.ended = Some(ended);
            });
        if started.is_err() {
            self.cancel = None;
            self.problem = Some(Problem::BrokeOff);
            return;
        }
        let round = self.round;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SHOW_EVERY).await;
                let (events, last, ended) = {
                    let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
                    (
                        std::mem::take(&mut inbox.events),
                        inbox.last_event_id,
                        inbox.ended.take(),
                    )
                };
                let finished = ended.is_some();
                let alive = this.update(cx, |this, cx| {
                    if this.round != round {
                        return;
                    }
                    this.take_events(events);
                    if let Some(ended) = ended {
                        if last.is_some() {
                            this.last_event_id = last;
                        }
                        this.stream_ended(&ended, cx);
                    }
                    cx.notify();
                });
                if finished || alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn take_events(&mut self, events: Vec<ProgressEvent>) {
        for event in events {
            match event {
                ProgressEvent::Step(p) | ProgressEvent::Heartbeat(p) => {
                    if p.step > 0 && self.phase != Phase::Finalizing {
                        self.phase = Phase::Training;
                    }
                    if let Some(loss) = p.loss.filter(|_| p.step > self.last_step && p.step > 0) {
                        self.losses.push(loss);
                        self.last_step = p.step;
                        trim(&mut self.losses);
                    }
                    self.progress = Some(progress_of(&p));
                    self.reopens = 0;
                }
                ProgressEvent::Complete(p) => {
                    self.phase = Phase::Completed;
                    if p.step > 0 {
                        self.progress = Some(progress_of(&p));
                    }
                }
                ProgressEvent::Failed(_) => self.phase = Phase::Error,
                // Studio follows another run now: the status read says which.
                ProgressEvent::Busy => {}
            }
        }
    }

    fn stream_ended(&mut self, ended: &Result<Ended, StreamFailure>, cx: &mut Context<'_, Self>) {
        self.cancel = None;
        match ended {
            Ok(Ended::Done | Ended::Cancelled) => {}
            Ok(Ended::BrokeOff) | Err(StreamFailure::TimedOut | StreamFailure::Broken(_)) => {
                if self.phase.is_running() && self.reopens < REOPENS {
                    self.reopens += 1;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(3)).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.cancel.is_none() && this.phase.is_running() {
                                this.open_stream(cx);
                            }
                        });
                    })
                    .detach();
                } else if self.phase.is_running() {
                    self.problem = Some(Problem::BrokeOff);
                }
            }
            Err(failure) => {
                let problem = problem_of_stream(failure);
                self.refused(problem, cx);
            }
        }
        self.read_status(cx);
    }

    fn close_stream(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Builds a request with the engine key; `None`, with the reason
    /// shown, when there is none.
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
        let built = runner.key(Access::Full).map(|key| make(client, key));
        match built {
            Some(Ok(request)) => Some(request),
            Some(Err(refused)) => {
                logbook::note(&format!("training: request not built: {refused:?}"));
                self.problem = Some(match refused {
                    client::BuildRefused::BadDataset => {
                        Problem::Form(flinttrade_view::training::FormProblem::DatasetType)
                    }
                    _ => Problem::Forbidden,
                });
                cx.notify();
                None
            }
            None => {
                self.problem = Some(Problem::NotConnected);
                cx.notify();
                None
            }
        }
    }

    /// Sends one request off the UI thread and reads its answer as `T`.
    fn exchange<T: serde::de::DeserializeOwned + Send + 'static>(
        &mut self,
        request: Request,
        limits: Limits,
        cx: &mut Context<'_, Self>,
        then: impl FnOnce(&mut Self, Result<T, Problem>, &mut Context<'_, Self>) + 'static,
    ) {
        let address = self.runner.read(cx).address();
        let answer = cx.background_executor().spawn(async move {
            match http::send_studio(&address, request, limits) {
                Ok(response) => client::read::<T>(response.status, &response.body)
                    .map_err(|error| problem_of_answer(&error)),
                Err(failure) => Err(problem_of_failure(&failure)),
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

    fn refused(&mut self, problem: Problem, cx: &mut Context<'_, Self>) {
        if problem == Problem::KeyRefused {
            self.runner.update(cx, |runner, cx| runner.key_refused(cx));
        }
        self.problem = Some(problem);
    }
}

/// Reads the dataset at `path` and the name it is uploaded under, refusing
/// a file over Studio's upload limit before reading it.
fn read_dataset(path: &str) -> Result<(String, Vec<u8>), Problem> {
    let limit_mb = client::DATASET_UPLOAD_LIMIT_BYTES / (1024 * 1024);
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(client::dataset_file_name)
        .ok_or(Problem::Form(
            flinttrade_view::training::FormProblem::DatasetType,
        ))?;
    let size = std::fs::metadata(path)
        .map_err(|_| Problem::DatasetUnreadable)?
        .len();
    if size > client::DATASET_UPLOAD_LIMIT_BYTES {
        return Err(Problem::DatasetTooLarge(limit_mb));
    }
    if size == 0 {
        return Err(Problem::DatasetUnreadable);
    }
    let bytes = std::fs::read(path).map_err(|_| Problem::DatasetUnreadable)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > client::DATASET_UPLOAD_LIMIT_BYTES {
        return Err(Problem::DatasetTooLarge(limit_mb));
    }
    Ok((name, bytes))
}

/// Studio's start request for a checked form and its uploaded dataset.
fn start_request(checked: &Checked, stored_path: String, id: &str) -> TrainingStartRequest {
    TrainingStartRequest {
        model_name: checked.model.clone(),
        training_type: match checked.method {
            Method::Lora | Method::Qlora => TrainingType::Lora,
            Method::Full => TrainingType::Full,
        },
        format_type: defaults::FORMAT_TYPE.to_owned(),
        local_datasets: vec![stored_path],
        hf_dataset: None,
        project_name: None,
        start_request_id: id.to_owned(),
        is_decision: checked.decision,
        model_subfolder: None,
        num_epochs: checked.epochs,
        learning_rate: checked.learning_rate.clone(),
        batch_size: checked.batch_size,
        gradient_accumulation_steps: checked.grad_accum,
        max_seq_length: checked.seq_length,
        max_steps: checked.max_steps,
        load_in_4bit: checked.method.load_in_4bit(checked.decision),
        lora_r: checked.lora_r,
        lora_alpha: checked.lora_alpha,
        ..TrainingStartRequest::new(String::new(), String::new())
    }
}

/// A fresh start request id Studio takes: `flinttrade-train-` and the time
/// in nanoseconds since 1970.
fn new_request_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    format!("flinttrade-train-{nanos}-{}", std::process::id())
}

fn trim(losses: &mut Vec<f64>) {
    if losses.len() > MAX_LOSSES {
        let extra = losses.len() - MAX_LOSSES;
        losses.drain(..extra);
    }
}

const fn phase_of(phase: wire::TrainingPhase) -> Phase {
    use wire::TrainingPhase as T;
    match phase {
        T::Idle => Phase::Idle,
        T::LoadingModel => Phase::LoadingModel,
        T::LoadingDataset => Phase::LoadingDataset,
        T::Configuring => Phase::Configuring,
        T::Training => Phase::Training,
        T::TrainingDrafter => Phase::TrainingDrafter,
        T::Unknown => Phase::Working,
        T::Finalizing => Phase::Finalizing,
        T::Completed => Phase::Completed,
        T::Error => Phase::Error,
        T::Stopped => Phase::Stopped,
    }
}

const fn progress_of(p: &wire::TrainingProgress) -> Progress {
    Progress {
        step: p.step,
        total_steps: p.total_steps,
        loss: p.loss,
        percent: p.progress_percent,
        epoch: p.epoch,
        eta_seconds: p.eta_seconds,
    }
}

fn hardware_of(hardware: wire::Hardware) -> Hardware {
    Hardware {
        available: hardware.available,
        backend: hardware.backend,
        gpus: hardware
            .devices
            .into_iter()
            .map(|d| Gpu {
                name: d.name,
                busy_percent: d.gpu_utilization_pct,
                used_gb: d.vram_used_gb,
                total_gb: d.vram_total_gb,
                temperature_c: d.temperature_c,
                power_w: d.power_draw_w,
            })
            .collect(),
    }
}

fn run_of(run: wire::TrainingRunSummary) -> RunInfo {
    RunInfo {
        status: match run.status {
            wire::RunStatus::Running => RunStatus::Running,
            wire::RunStatus::Completed => RunStatus::Completed,
            wire::RunStatus::Stopped => RunStatus::Stopped,
            wire::RunStatus::Error => RunStatus::Error,
            wire::RunStatus::Unknown => RunStatus::Other,
        },
        started: engine_time(&run.started_at),
        model: run.model_name,
        dataset: run.display_name.unwrap_or(run.dataset_name),
        duration_seconds: run.duration_seconds,
        final_loss: run.final_loss,
        error: run.error_message,
        can_resume: run.can_resume,
        has_files: run.artifacts_available,
        id: run.id,
    }
}

/// Whether the decision model's market-hours lock holds now.
fn locked() -> bool {
    rules::switch_allowed(&Calendar::default(), &rules::SWITCH_LOCK_VENUES, now_ist()).is_err()
}

/// The last part of an export's folder, which is all the tab shows of it.
fn folder_name(path: &str) -> String {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default()
}

fn problem_of_answer(error: &AnswerError) -> Problem {
    match error {
        AnswerError::Unauthorized => Problem::KeyRefused,
        AnswerError::Forbidden => Problem::Forbidden,
        AnswerError::NotFound(detail)
        | AnswerError::Refused { detail, .. }
        | AnswerError::Failed { detail, .. } => Problem::StudioSaid(detail.clone()),
        AnswerError::Unreadable(_) | AnswerError::WrongModel { .. } => Problem::Unreadable,
    }
}

const fn problem_of_failure(failure: &Failure) -> Problem {
    match failure {
        Failure::NotRunning | Failure::Secure => Problem::NoAnswer,
        Failure::TimedOut => Problem::TimedOut,
        Failure::Broken(_) => Problem::Unreadable,
        Failure::TooLarge => Problem::TooLarge,
    }
}

fn problem_of_stream(failure: &StreamFailure) -> Problem {
    match failure {
        StreamFailure::NotRunning | StreamFailure::Secure => Problem::NoAnswer,
        StreamFailure::TimedOut => Problem::TimedOut,
        StreamFailure::Broken(_) | StreamFailure::Stream(_) => Problem::Unreadable,
        StreamFailure::TooLarge => Problem::TooLarge,
        StreamFailure::Answer(error) => problem_of_answer(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::training::{DATASET_TYPES, Field};

    fn checked(method: Method, decision: bool) -> Checked {
        let mut form = Form {
            model: "unsloth/Qwen3-0.6B".to_owned(),
            dataset: "/data/fills.parquet".to_owned(),
            method,
            decision,
            ..Form::default()
        };
        form.set(Field::Epochs, "2");
        check_form(&form).expect("checks")
    }

    #[::core::prelude::v1::test]
    fn the_start_request_sends_studios_own_words() {
        let id = new_request_id();
        assert!(client::is_request_id(&id), "{id}");
        let start = start_request(
            &checked(Method::Qlora, false),
            "/s/1_fills.parquet".into(),
            &id,
        );
        let json = serde_json::to_value(&start).expect("json");
        assert_eq!(json["training_type"], "LoRA/QLoRA");
        assert_eq!(json["load_in_4bit"], true);
        assert_eq!(json["format_type"], "auto");
        assert_eq!(json["num_epochs"], 2);
        assert_eq!(json["local_datasets"][0], "/s/1_fills.parquet");
        assert!(json.get("learning_rate").is_none(), "left to Studio");

        let full = start_request(&checked(Method::Full, false), "x".into(), &id);
        let json = serde_json::to_value(&full).expect("json");
        assert_eq!(json["training_type"], "Full Finetuning");
        assert_eq!(json["load_in_4bit"], false);

        let decision = start_request(&checked(Method::Lora, true), "x".into(), &id);
        let json = serde_json::to_value(&decision).expect("json");
        assert_eq!(json["is_decision"], true);
        assert!(
            json.get("load_in_4bit").is_none(),
            "the recipe's, never 4-bit"
        );
    }

    #[::core::prelude::v1::test]
    fn an_export_shows_only_its_folder_name() {
        assert_eq!(folder_name("job_1-gguf"), "job_1-gguf");
        assert_eq!(
            folder_name("/home/u/.unsloth/studio/exports/job_1-gguf/"),
            "job_1-gguf"
        );
        assert_eq!(
            folder_name("C:\\Users\\u\\exports\\job_1-gguf"),
            "job_1-gguf"
        );
        assert_eq!(EXPORT_QUANT, "Q4_K_M");
    }

    #[::core::prelude::v1::test]
    fn a_dataset_studio_holds_is_sent_as_it_is() {
        let mut form = Form {
            model: "unsloth/Qwen3-0.6B".to_owned(),
            stored: Some("/s/datasets/recipes/journal_labels".to_owned()),
            ..Form::default()
        };
        form.set(Field::Epochs, "1");
        let checked = check_form(&form).expect("checks");
        let start = start_request(&checked, checked.dataset.clone(), &new_request_id());
        assert_eq!(start.local_datasets, ["/s/datasets/recipes/journal_labels"]);
        assert!(start.refusal().is_none());
    }

    #[::core::prelude::v1::test]
    fn the_view_takes_the_same_files_as_studio() {
        let mut ours = DATASET_TYPES.to_vec();
        let mut studios = client::DATASET_EXTENSIONS.to_vec();
        ours.sort_unstable();
        studios.sort_unstable();
        assert_eq!(ours, studios);
    }

    #[::core::prelude::v1::test]
    fn a_missing_or_unknown_dataset_is_refused_before_upload() {
        assert_eq!(
            read_dataset("/nowhere/at/all.parquet").map(|(n, _)| n),
            Err(Problem::DatasetUnreadable)
        );
        assert!(matches!(
            read_dataset("/nowhere/notes.txt"),
            Err(Problem::Form(_))
        ));
    }

    #[::core::prelude::v1::test]
    fn studio_s_words_map_onto_the_tab() {
        assert_eq!(phase_of(wire::TrainingPhase::Finalizing), Phase::Finalizing);
        assert!(!phase_of(wire::TrainingPhase::Stopped).is_running());
        assert_eq!(
            problem_of_answer(&AnswerError::Refused {
                status: 409,
                detail: "Training already active".to_owned()
            }),
            Problem::StudioSaid("Training already active".to_owned())
        );
        assert_eq!(
            problem_of_stream(&StreamFailure::Answer(AnswerError::Unauthorized)),
            Problem::KeyRefused
        );
        let mut losses: Vec<f64> = (0..MAX_LOSSES + 5).map(|i| i as f64).collect();
        trim(&mut losses);
        assert_eq!(losses.len(), MAX_LOSSES);
        assert!((losses[0] - 5.0).abs() < f64::EPSILON);
    }

    #[::core::prelude::v1::test]
    fn training_reaches_no_engine_and_uses_the_engine_key() {
        let source = include_str!("train.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("Engine", "Link"),
            concat!("Access::", "Inference"),
            concat!("la", "ya_"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }
}
