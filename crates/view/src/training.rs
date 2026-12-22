//! The Studio window's Train tab, in words: fine-tuning a model, or a
//! decision model, in the Unsloth Studio the desk is connected to.
//!
//! The desk's training entity fills the plain types here ([`Form`],
//! [`TrainStatus`], [`Progress`], [`Hardware`], [`RunInfo`]) from what
//! Studio sends, and the functions here check the form and word the rest:
//! the status line, which buttons are live, the progress line, the loss
//! chart's points, the hardware lines and the past runs. Like
//! [`crate::assistant`], this crate does not depend on the Studio crate, so
//! the desk maps Studio's types onto these and turns a [`Checked`] form
//! into Studio's start request.
//!
//! Training only makes a model. Nothing here places an order, and the tab
//! drives Studio only: the Laya model the desk already uses is untouched.

use flinttrade_core::ist::IstDateTime;
use rust_decimal::Decimal;

use crate::assistant::StatusLine;
use crate::en_in;
use crate::system::{Line, Tone};
use crate::words::training as w;

/// The file types Studio takes as a dataset, by extension, lowercase.
pub const DATASET_TYPES: [&str; 4] = ["parquet", "jsonl", "json", "csv"];

/// How a model is trained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    /// A LoRA adapter on a 16-bit model.
    #[default]
    Lora,
    /// A LoRA adapter on a 4-bit model. Not for a decision model.
    Qlora,
    /// Every weight.
    Full,
}

impl Method {
    /// The choices, in the order the tab shows them.
    pub const ALL: [Self; 3] = [Self::Lora, Self::Qlora, Self::Full];

    /// Its name on the button.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lora => w::LORA,
            Self::Qlora => w::QLORA,
            Self::Full => w::FULL,
        }
    }

    /// Whether a decision model can be trained this way: Studio trains
    /// decision models in 16-bit only.
    #[must_use]
    pub const fn allowed(self, decision: bool) -> bool {
        !(decision && matches!(self, Self::Qlora))
    }

    /// Whether the LoRA fields apply.
    #[must_use]
    pub const fn uses_lora(self) -> bool {
        matches!(self, Self::Lora | Self::Qlora)
    }

    /// `load_in_4bit` as the start request sends it. A decision model sends
    /// none, so Studio takes its recipe's and forces 16-bit; otherwise QLoRA
    /// is 4-bit, and LoRA and a full fine-tune are 16-bit.
    #[must_use]
    pub const fn load_in_4bit(self, decision: bool) -> Option<bool> {
        if decision {
            return None;
        }
        Some(matches!(self, Self::Qlora))
    }
}

/// One hyper-parameter field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// Epochs.
    Epochs,
    /// Learning rate.
    LearningRate,
    /// Batch size.
    BatchSize,
    /// Gradient accumulation steps.
    GradAccum,
    /// Sequence length.
    SeqLength,
    /// Step limit.
    MaxSteps,
    /// LoRA rank.
    LoraR,
    /// LoRA alpha.
    LoraAlpha,
}

impl Field {
    /// Every field, in the order the tab shows them.
    pub const ALL: [Self; 8] = [
        Self::Epochs,
        Self::LearningRate,
        Self::BatchSize,
        Self::GradAccum,
        Self::SeqLength,
        Self::MaxSteps,
        Self::LoraR,
        Self::LoraAlpha,
    ];

    /// Its label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Epochs => w::EPOCHS,
            Self::LearningRate => w::LEARNING_RATE,
            Self::BatchSize => w::BATCH_SIZE,
            Self::GradAccum => w::GRAD_ACCUM,
            Self::SeqLength => w::SEQ_LENGTH,
            Self::MaxSteps => w::MAX_STEPS,
            Self::LoraR => w::LORA_R,
            Self::LoraAlpha => w::LORA_ALPHA,
        }
    }

    /// The whole-number range Studio accepts, at the pinned commit; `None`
    /// for the learning rate, which is a number above 0 and below 1.
    #[must_use]
    pub const fn range(self) -> Option<(u32, u32)> {
        match self {
            Self::Epochs => Some((0, 1000)),
            Self::LearningRate => None,
            Self::BatchSize | Self::GradAccum => Some((1, 4096)),
            Self::SeqLength => Some((1, 2_000_000)),
            Self::MaxSteps => Some((0, 1_000_000)),
            Self::LoraR => Some((1, 16_384)),
            Self::LoraAlpha => Some((1, 32_768)),
        }
    }

    /// Whether it applies to `method`: the LoRA fields only to LoRA and
    /// QLoRA.
    #[must_use]
    pub const fn applies(self, method: Method) -> bool {
        !matches!(self, Self::LoraR | Self::LoraAlpha) || method.uses_lora()
    }

    /// What an empty field means, shown in grey: Studio's default at the
    /// pinned commit, or the recipe's for a decision model (whose full
    /// fine-tune Studio gives 2.5e-5 when the recipe has no rate).
    #[must_use]
    pub const fn placeholder(self, decision: bool) -> &'static str {
        if matches!(self, Self::MaxSteps) {
            return w::NO_STEP_LIMIT;
        }
        if decision {
            return w::FROM_RECIPE;
        }
        match self {
            Self::Epochs | Self::BatchSize | Self::GradAccum => "1",
            Self::LearningRate => "2e-4",
            Self::SeqLength => "2048",
            Self::LoraR | Self::LoraAlpha => "16",
            Self::MaxSteps => w::NO_STEP_LIMIT,
        }
    }
}

/// The form as typed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Form {
    /// The base model: a Hugging Face id or a folder Studio can read.
    pub model: String,
    /// The dataset file's path on this computer.
    pub dataset: String,
    /// A dataset Studio already holds, chosen from its list: its path on
    /// Studio's computer. When set, the file box is not used and nothing
    /// is uploaded.
    pub stored: Option<String>,
    /// How it is trained.
    pub method: Method,
    /// Whether it trains a decision model.
    pub decision: bool,
    /// The fields, in [`Field::ALL`] order; empty uses Studio's value.
    pub fields: [String; 8],
}

impl Form {
    /// The text in `field`.
    #[must_use]
    pub fn get(&self, field: Field) -> &str {
        &self.fields[Self::index(field)]
    }

    /// Sets the text in `field`.
    pub fn set(&mut self, field: Field, text: impl Into<String>) {
        self.fields[Self::index(field)] = text.into();
    }

    fn index(field: Field) -> usize {
        Field::ALL.iter().position(|f| *f == field).unwrap_or(0)
    }
}

/// A form that passed [`check_form`]: what goes into the start request.
/// `None` leaves a field out, so Studio uses its own value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The base model, trimmed.
    pub model: String,
    /// The dataset file's path, trimmed, or the path on Studio's computer
    /// of a dataset it already holds.
    pub dataset: String,
    /// Whether [`Checked::dataset`] is already in Studio, so nothing is
    /// uploaded.
    pub stored: bool,
    /// How it is trained.
    pub method: Method,
    /// Whether it trains a decision model.
    pub decision: bool,
    /// `num_epochs`.
    pub epochs: Option<u32>,
    /// `learning_rate`, as typed.
    pub learning_rate: Option<String>,
    /// `batch_size`.
    pub batch_size: Option<u32>,
    /// `gradient_accumulation_steps`.
    pub grad_accum: Option<u32>,
    /// `max_seq_length`.
    pub seq_length: Option<u32>,
    /// `max_steps`.
    pub max_steps: Option<u32>,
    /// `lora_r`, LoRA and QLoRA only.
    pub lora_r: Option<u32>,
    /// `lora_alpha`, LoRA and QLoRA only.
    pub lora_alpha: Option<u32>,
}

/// Why the form cannot start a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormProblem {
    /// No base model.
    NoModel,
    /// No dataset file.
    NoDataset,
    /// A file type Studio does not take.
    DatasetType,
    /// QLoRA with the decision toggle on.
    QloraDecision,
    /// A whole-number field out of Studio's range, or not a number.
    OutOfRange(Field),
    /// The learning rate is not a number above 0 and below 1.
    LearningRate,
}

impl FormProblem {
    /// The words for it, a whole sentence.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::NoModel => w::NEED_MODEL.to_owned(),
            Self::NoDataset => w::NEED_DATASET.to_owned(),
            Self::DatasetType => w::DATASET_TYPE.to_owned(),
            Self::QloraDecision => w::QLORA_DECISION.to_owned(),
            Self::LearningRate => w::BAD_LEARNING_RATE.to_owned(),
            Self::OutOfRange(field) => {
                let (low, high) = field.range().unwrap_or((0, 0));
                w::out_of_range(field.label(), low, high)
            }
        }
    }
}

/// The dataset path's extension, if it is one Studio takes.
#[must_use]
pub fn dataset_type(path: &str) -> Option<&'static str> {
    let name = path.trim().rsplit(['/', '\\']).next().unwrap_or_default();
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    let ext = ext.to_ascii_lowercase();
    DATASET_TYPES.into_iter().find(|t| *t == ext)
}

/// Checks the form against what Studio accepts at the pinned commit, so a
/// run Studio would refuse is not started.
///
/// # Errors
///
/// The first [`FormProblem`], top to bottom.
pub fn check_form(form: &Form) -> Result<Checked, FormProblem> {
    let model = form.model.trim();
    if model.is_empty() {
        return Err(FormProblem::NoModel);
    }
    let stored = form
        .stored
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let dataset = stored.unwrap_or_else(|| form.dataset.trim());
    if dataset.is_empty() {
        return Err(FormProblem::NoDataset);
    }
    // A dataset Studio holds may be a recipe's folder: Studio checks it.
    if stored.is_none() && dataset_type(dataset).is_none() {
        return Err(FormProblem::DatasetType);
    }
    if !form.method.allowed(form.decision) {
        return Err(FormProblem::QloraDecision);
    }
    let whole = |field: Field| -> Result<Option<u32>, FormProblem> {
        if !field.applies(form.method) {
            return Ok(None);
        }
        let text = form.get(field).trim();
        if text.is_empty() {
            return Ok(None);
        }
        let (low, high) = field.range().unwrap_or((0, u32::MAX));
        let value: u32 = text
            .replace(',', "")
            .parse()
            .map_err(|_| FormProblem::OutOfRange(field))?;
        if (low..=high).contains(&value) {
            Ok(Some(value))
        } else {
            Err(FormProblem::OutOfRange(field))
        }
    };
    let epochs = whole(Field::Epochs)?;
    let learning_rate = {
        let text = form.get(Field::LearningRate).trim();
        if text.is_empty() {
            None
        } else {
            match text.parse::<f64>() {
                Ok(value) if value > 0.0 && value < 1.0 && value.is_finite() => {
                    Some(text.to_owned())
                }
                _ => return Err(FormProblem::LearningRate),
            }
        }
    };
    Ok(Checked {
        model: model.to_owned(),
        dataset: dataset.to_owned(),
        stored: stored.is_some(),
        method: form.method,
        decision: form.decision,
        epochs,
        learning_rate,
        batch_size: whole(Field::BatchSize)?,
        grad_accum: whole(Field::GradAccum)?,
        seq_length: whole(Field::SeqLength)?,
        max_steps: whole(Field::MaxSteps)?,
        lora_r: whole(Field::LoraR)?,
        lora_alpha: whole(Field::LoraAlpha)?,
    })
}

/// Where a run is, as Studio names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// No run.
    #[default]
    Idle,
    /// Loading the model.
    LoadingModel,
    /// Loading the dataset.
    LoadingDataset,
    /// Getting ready.
    Configuring,
    /// Training.
    Training,
    /// Training the drafter, after the fine-tune.
    TrainingDrafter,
    /// A step a newer Studio sends that the desk does not know; taken as a
    /// run still going.
    Working,
    /// Saving.
    Finalizing,
    /// Finished.
    Completed,
    /// Failed.
    Error,
    /// Stopped.
    Stopped,
}

impl Phase {
    /// Whether a run is going: not idle and not ended.
    #[must_use]
    pub const fn is_running(self) -> bool {
        !matches!(
            self,
            Self::Idle | Self::Completed | Self::Error | Self::Stopped
        )
    }

    /// Its word and tone.
    #[must_use]
    pub const fn word(self) -> (&'static str, Tone) {
        match self {
            Self::Idle => (w::NO_RUN, Tone::Plain),
            Self::LoadingModel => (w::LOADING_MODEL, Tone::Plain),
            Self::LoadingDataset => (w::LOADING_DATASET, Tone::Plain),
            Self::Configuring => (w::CONFIGURING, Tone::Plain),
            Self::Training => (w::TRAINING, Tone::Good),
            Self::TrainingDrafter => (w::TRAINING_DRAFTER, Tone::Good),
            Self::Working => (w::WORKING, Tone::Plain),
            Self::Finalizing => (w::FINALIZING, Tone::Plain),
            Self::Completed => (w::COMPLETED, Tone::Good),
            Self::Error => (w::FAILED, Tone::Bad),
            Self::Stopped => (w::STOPPED, Tone::Warn),
        }
    }
}

/// Whether the desk can reach Studio. The same as the Assistant's.
pub use crate::assistant::Reach;

/// What the tab is busy with, besides the run itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Activity {
    /// Nothing.
    #[default]
    Idle,
    /// Copying the dataset into Studio.
    Uploading,
    /// Asking Studio to start.
    Starting,
    /// Asking Studio to stop.
    Stopping,
    /// Reading a past run to resume it.
    Resuming,
    /// Deleting a past run or an uploaded dataset.
    Deleting,
}

/// Why a step of the tab did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The desk is not connected to Studio, so it holds no key.
    NotConnected,
    /// Studio did not accept the key; the desk has dropped it.
    KeyRefused,
    /// Studio said the key cannot do that.
    Forbidden,
    /// Nothing answered at Studio's address.
    NoAnswer,
    /// Studio stopped answering.
    TimedOut,
    /// The progress stream stopped part way.
    BrokeOff,
    /// An answer longer than the desk reads.
    TooLarge,
    /// An answer the desk cannot read.
    Unreadable,
    /// The dataset file could not be read on this computer.
    DatasetUnreadable,
    /// The dataset file is over Studio's upload limit, in MB.
    DatasetTooLarge(u64),
    /// The form cannot start a run.
    Form(FormProblem),
    /// Studio's own words about what went wrong.
    StudioSaid(String),
}

impl Problem {
    /// The words for it, a whole sentence.
    #[must_use]
    pub fn sentence(&self) -> String {
        match self {
            Self::NotConnected => w::NOT_CONNECTED.to_owned(),
            Self::KeyRefused => w::KEY_REFUSED.to_owned(),
            Self::Forbidden => w::FORBIDDEN.to_owned(),
            Self::NoAnswer => w::NO_ANSWER.to_owned(),
            Self::TimedOut => w::TIMED_OUT.to_owned(),
            Self::BrokeOff => w::BROKE_OFF.to_owned(),
            Self::TooLarge => w::TOO_LARGE.to_owned(),
            Self::Unreadable => w::UNREADABLE.to_owned(),
            Self::DatasetUnreadable => w::DATASET_UNREADABLE.to_owned(),
            Self::DatasetTooLarge(limit) => w::dataset_too_large(*limit),
            Self::Form(problem) => problem.sentence(),
            Self::StudioSaid(detail) => w::studio_said(detail),
        }
    }
}

/// A run's latest progress, from Studio's progress stream.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Progress {
    /// The step done.
    pub step: i64,
    /// The steps in all; 0 or below when Studio does not know yet.
    pub total_steps: i64,
    /// The latest training loss.
    pub loss: Option<f64>,
    /// Done, in percent.
    pub percent: f64,
    /// The epoch, with its fraction.
    pub epoch: Option<f64>,
    /// Seconds left, as Studio guesses.
    pub eta_seconds: Option<f64>,
}

/// Everything the status line and the buttons go by.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrainStatus {
    /// Whether Studio can be reached.
    pub reach: Reach,
    /// What the tab is busy with.
    pub activity: Activity,
    /// Where the run is.
    pub phase: Phase,
    /// Studio's own line about the run.
    pub message: Option<String>,
    /// The run's latest progress.
    pub progress: Option<Progress>,
    /// The last thing that went wrong.
    pub problem: Option<Problem>,
    /// Whether the decision model's market-hours lock holds now: a start,
    /// a resume or an export unloads or loads models in Studio, so none
    /// begins while it holds.
    pub locked: bool,
}

/// The status line over the run: reach first, then what the tab is busy
/// with, the last problem, then the run's phase.
#[must_use]
pub fn status_line(status: &TrainStatus) -> StatusLine {
    let line = |text: String, tone| StatusLine { text, tone };
    match status.reach {
        Reach::NotConnected => return line(w::NOT_CONNECTED.to_owned(), Tone::Warn),
        Reach::Connecting => return line(w::CONNECTING.to_owned(), Tone::Plain),
        Reach::Ready => {}
    }
    match status.activity {
        Activity::Uploading => return line(w::UPLOADING.to_owned(), Tone::Plain),
        Activity::Starting => return line(w::STARTING.to_owned(), Tone::Plain),
        Activity::Stopping => return line(w::STOPPING.to_owned(), Tone::Plain),
        Activity::Resuming => return line(w::RESUMING.to_owned(), Tone::Plain),
        Activity::Deleting => return line(w::DELETING.to_owned(), Tone::Plain),
        Activity::Idle => {}
    }
    if let Some(problem) = &status.problem {
        return line(problem.sentence(), Tone::Bad);
    }
    if status.phase == Phase::Idle && status.locked {
        return line(w::LOCKED.to_owned(), Tone::Warn);
    }
    if status.phase == Phase::Idle {
        return line(w::READY.to_owned(), Tone::Good);
    }
    let (word, tone) = status.phase.word();
    match status.message.as_deref().map(str::trim) {
        Some(message) if !message.is_empty() && message != word => {
            line(format!("{word}. {message}"), tone)
        }
        _ => line(word.to_owned(), tone),
    }
}

/// What the tab's buttons may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buttons {
    /// Start training is allowed.
    pub start: bool,
    /// Stop is allowed.
    pub stop: bool,
    /// Refresh is allowed.
    pub refresh: bool,
    /// The form can be changed.
    pub edit: bool,
}

/// Which buttons are live. One run at a time: nothing starts while a run
/// goes or the tab is busy.
#[must_use]
pub fn buttons(status: &TrainStatus) -> Buttons {
    let ready = status.reach == Reach::Ready;
    let idle = status.activity == Activity::Idle;
    let running = status.phase.is_running();
    Buttons {
        start: ready && idle && !running && !status.locked,
        stop: ready && running && status.activity != Activity::Stopping,
        refresh: ready && idle,
        edit: idle && !running,
    }
}

fn decimal(value: f64, places: u32) -> Option<String> {
    let value = Decimal::try_from(value).ok()?;
    Some(en_in::number(value.round_dp(places), places))
}

fn seconds(value: f64) -> Option<u64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    // A run longer than u64 seconds cannot happen; a huge guess is cut.
    let whole = value.round().min(1.0e15);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(whole as u64)
}

/// The progress line: `Step 12 of 60 · loss 1.2345 · 20% · about 4 min 10
/// s left`. What Studio does not know yet is left out.
#[must_use]
pub fn progress_line(progress: &Progress) -> String {
    let mut parts = Vec::with_capacity(5);
    let step = en_in::quantity(progress.step.max(0));
    if progress.total_steps > 0 {
        parts.push(w::step_of(&step, &en_in::quantity(progress.total_steps)));
    } else {
        parts.push(w::step_of(&step, "?"));
    }
    if let Some(loss) = progress.loss.and_then(|v| decimal(v, 4)) {
        parts.push(w::loss(&loss));
    }
    if let Some(epoch) = progress.epoch.and_then(|v| decimal(v, 2)) {
        parts.push(w::epoch(&epoch));
    }
    if progress.total_steps > 0
        && let Some(percent) = decimal(progress.percent.clamp(0.0, 100.0), 0)
    {
        parts.push(format!("{percent}%"));
    }
    if let Some(eta) = progress.eta_seconds.and_then(seconds) {
        parts.push(w::left(&w::duration(eta)));
    }
    parts.join(" · ")
}

/// How far a bar of the progress shows, 0 to 1.
#[must_use]
pub fn progress_fraction(progress: &Progress) -> f32 {
    if progress.total_steps <= 0 {
        return 0.0;
    }
    #[allow(clippy::cast_possible_truncation)]
    let fraction = (progress.percent / 100.0).clamp(0.0, 1.0) as f32;
    fraction
}

/// The loss chart: each loss as `(x, y)` from 0 to 1, oldest at the left
/// and the highest loss at the top (`y` 1), with the range it covers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LossChart {
    /// The points, left to right.
    pub points: Vec<(f32, f32)>,
    /// The lowest loss, in words.
    pub low: Option<String>,
    /// The highest loss, in words.
    pub high: Option<String>,
}

/// The loss chart's points. Values that are not numbers are passed over.
#[must_use]
pub fn loss_chart(losses: &[f64]) -> LossChart {
    let finite: Vec<f64> = losses.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return LossChart::default();
    }
    let low = finite.iter().copied().fold(f64::INFINITY, f64::min);
    let high = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = high - low;
    let last = finite.len().saturating_sub(1).max(1);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let points = finite
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = if finite.len() == 1 {
                0.0
            } else {
                i as f64 / last as f64
            };
            let y = if span > 0.0 { (v - low) / span } else { 0.5 };
            (x as f32, y as f32)
        })
        .collect();
    LossChart {
        points,
        low: decimal(low, 4),
        high: decimal(high, 4),
    }
}

/// One GPU, as Studio reports it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Gpu {
    /// Its name.
    pub name: Option<String>,
    /// How busy it is, in percent.
    pub busy_percent: Option<f64>,
    /// Memory in use, in GB.
    pub used_gb: Option<f64>,
    /// Memory in all, in GB.
    pub total_gb: Option<f64>,
    /// Its temperature, in °C.
    pub temperature_c: Option<f64>,
    /// Its power draw, in watts.
    pub power_w: Option<f64>,
}

/// What Studio reports of the computer's GPUs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Hardware {
    /// Whether a GPU is there.
    pub available: bool,
    /// `cuda`, `rocm`, `xpu`, `mlx` or `cpu`.
    pub backend: String,
    /// The GPUs.
    pub gpus: Vec<Gpu>,
}

/// The hardware lines: per GPU its name, load, memory, temperature and
/// power, as far as Studio reports them.
#[must_use]
pub fn hardware_lines(hardware: &Hardware) -> Vec<Line> {
    let line = |label, value: String, tone| Line {
        label,
        value,
        detail: None,
        tone,
    };
    if !hardware.available || hardware.gpus.is_empty() {
        let backend = if hardware.backend.trim().is_empty() {
            "cpu"
        } else {
            hardware.backend.trim()
        };
        return vec![line(w::GPU, w::no_gpu(backend), Tone::Warn)];
    }
    let mut lines = Vec::new();
    for gpu in &hardware.gpus {
        let name = gpu.name.as_deref().unwrap_or("GPU");
        lines.push(line(
            w::GPU,
            w::device(name, hardware.backend.trim()),
            Tone::Plain,
        ));
        if let Some(busy) = gpu.busy_percent.and_then(|v| decimal(v, 0)) {
            lines.push(line(w::LOAD, w::busy(&format!("{busy}%")), Tone::Plain));
        }
        if let (Some(used), Some(total)) = (gpu.used_gb, gpu.total_gb)
            && let (Some(u), Some(t)) = (decimal(used, 2), decimal(total, 2))
        {
            let tone = if total > 0.0 && used / total >= 0.95 {
                Tone::Warn
            } else {
                Tone::Plain
            };
            lines.push(line(w::MEMORY, w::memory(&u, &t), tone));
        }
        if let Some(temp) = gpu.temperature_c
            && let Some(text) = decimal(temp, 0)
        {
            let tone = if temp >= 85.0 {
                Tone::Warn
            } else {
                Tone::Plain
            };
            lines.push(line(w::TEMPERATURE, w::temperature(&text), tone));
        }
        if let Some(power) = gpu.power_w.and_then(|v| decimal(v, 0)) {
            lines.push(line(w::POWER, w::power(&power), Tone::Plain));
        }
    }
    lines
}

/// How a past run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    /// Still going.
    Running,
    /// Finished.
    Completed,
    /// Stopped.
    Stopped,
    /// Failed.
    Error,
    /// A state a newer Studio sends that the desk does not know.
    Other,
}

/// One past run, as Studio lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInfo {
    /// Its id.
    pub id: String,
    /// How it ended.
    pub status: RunStatus,
    /// The base model.
    pub model: String,
    /// The dataset's name.
    pub dataset: String,
    /// When it started, in IST.
    pub started: Option<IstDateTime>,
    /// How long it ran.
    pub duration_seconds: Option<f64>,
    /// Its last loss.
    pub final_loss: Option<f64>,
    /// Why it failed.
    pub error: Option<String>,
    /// Studio says it can go on from where it stopped.
    pub can_resume: bool,
    /// Its files are still on Studio's computer, so it can be exported.
    pub has_files: bool,
}

/// One past run as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRow {
    /// Its id, for the row's key.
    pub id: String,
    /// `model · dataset`.
    pub title: String,
    /// `Finished`, `Stopped`, `Failed` or `Running`.
    pub state: &'static str,
    /// The state's tone.
    pub tone: Tone,
    /// When it started, how long it took and its final loss, or why it
    /// failed.
    pub detail: String,
    /// What its buttons may do now.
    pub actions: RunActions,
}

/// What a past run's buttons may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunActions {
    /// Go on from where it stopped.
    pub resume: bool,
    /// Export it as GGUF files.
    pub export: bool,
    /// Delete it from Studio's list, keeping its files.
    pub delete: bool,
}

/// Which of a past run's buttons are live: nothing while the tab is busy
/// or a run goes; resume and export, which change the models Studio holds,
/// not while the lock holds or an export runs.
#[must_use]
pub fn run_actions(status: &TrainStatus, run: &RunInfo, exporting: bool) -> RunActions {
    let free = status.reach == Reach::Ready
        && status.activity == Activity::Idle
        && !status.phase.is_running()
        && run.status != RunStatus::Running;
    let heavy = free && !status.locked && !exporting;
    RunActions {
        resume: heavy && run.can_resume,
        export: heavy
            && run.has_files
            && matches!(run.status, RunStatus::Completed | RunStatus::Stopped),
        delete: free && !exporting,
    }
}

/// The past runs' rows, in Studio's order (newest first).
#[must_use]
pub fn run_rows(status: &TrainStatus, runs: &[RunInfo], exporting: bool) -> Vec<RunRow> {
    runs.iter()
        .map(|run| {
            let (state, tone) = match run.status {
                RunStatus::Running => (w::RUNNING, Tone::Plain),
                RunStatus::Completed => (w::COMPLETED, Tone::Good),
                RunStatus::Stopped => (w::STOPPED, Tone::Warn),
                RunStatus::Error => (w::FAILED, Tone::Bad),
                RunStatus::Other => (w::OTHER_STATE, Tone::Plain),
            };
            let mut detail = Vec::with_capacity(3);
            if let Some(started) = run.started {
                detail.push(en_in::date_time(started));
            }
            if let Some(took) = run.duration_seconds.and_then(seconds) {
                detail.push(w::took(&w::duration(took)));
            }
            if let Some(loss) = run.final_loss.and_then(|v| decimal(v, 4)) {
                detail.push(w::final_loss(&loss));
            }
            let mut detail = detail.join(" · ");
            if run.status == RunStatus::Error
                && let Some(error) = run.error.as_deref().filter(|e| !e.trim().is_empty())
            {
                if !detail.is_empty() {
                    detail.push_str(". ");
                }
                detail.push_str(&w::studio_said(error));
            }
            RunRow {
                id: run.id.clone(),
                title: format!("{} · {}", run.model, run.dataset),
                state,
                tone,
                detail,
                actions: run_actions(status, run, exporting),
            }
        })
        .collect()
}

/// A dataset Studio holds, as its list gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioDataset {
    /// Its id: for an upload, what deletes it.
    pub id: String,
    /// Its name.
    pub label: String,
    /// Its path on Studio's computer, which a start takes.
    pub path: String,
    /// Uploaded, rather than made by a recipe.
    pub upload: bool,
    /// Its rows, when Studio knows them.
    pub rows: Option<u64>,
}

/// One of Studio's datasets as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetRow {
    /// Its id, for the row's buttons.
    pub id: String,
    /// Its name.
    pub title: String,
    /// `Uploaded` or `From a recipe`, and its rows.
    pub detail: String,
    /// The form trains on it now.
    pub chosen: bool,
    /// Use may be pressed.
    pub can_use: bool,
    /// Delete may be pressed: uploads only, never the one chosen.
    pub can_delete: bool,
}

/// The dataset rows, with `chosen` the path the form trains on.
#[must_use]
pub fn dataset_rows(
    status: &TrainStatus,
    datasets: &[StudioDataset],
    chosen: Option<&str>,
) -> Vec<DatasetRow> {
    let edit = buttons(status).edit && status.reach == Reach::Ready;
    datasets
        .iter()
        .map(|d| {
            let mut detail = vec![
                if d.upload {
                    w::UPLOADED
                } else {
                    w::MADE_BY_RECIPE
                }
                .to_owned(),
            ];
            if let Some(rows) = d.rows {
                detail.push(w::rows(&en_in::quantity(
                    i64::try_from(rows).unwrap_or(i64::MAX),
                )));
            }
            let is_chosen = chosen == Some(d.path.as_str());
            DatasetRow {
                id: d.id.clone(),
                title: d.label.clone(),
                detail: detail.join(" · "),
                chosen: is_chosen,
                can_use: edit,
                can_delete: edit && d.upload && !is_chosen,
            }
        })
        .collect()
}

/// Where an export stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportStage {
    /// Asked for, no answer yet.
    Asking,
    /// Loading the checkpoint.
    Loading,
    /// Writing the files.
    Exporting,
    /// Done.
    Done,
    /// Failed.
    Failed,
    /// Cancelled.
    Cancelled,
}

impl ExportStage {
    /// Whether it has ended.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

/// An export of a past run as GGUF files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportJob {
    /// The run exported.
    pub run: String,
    /// Where it stands.
    pub stage: ExportStage,
    /// Exports done, and asked for.
    pub done: u32,
    /// Exports asked for.
    pub total: u32,
    /// The folders written, under Studio's exports folder.
    pub folders: Vec<String>,
    /// Studio's words when it failed.
    pub error: Option<String>,
}

/// The export's line.
#[must_use]
pub fn export_line(job: &ExportJob) -> StatusLine {
    let line = |text: String, tone| StatusLine { text, tone };
    match job.stage {
        ExportStage::Asking | ExportStage::Loading => {
            line(w::export_loading(&job.run), Tone::Plain)
        }
        ExportStage::Exporting => line(w::export_writing(&job.run), Tone::Plain),
        ExportStage::Done => line(
            w::export_done(&job.run, &job.folders.join(", ")),
            Tone::Good,
        ),
        ExportStage::Cancelled => line(w::EXPORT_CANCELLED.to_owned(), Tone::Warn),
        ExportStage::Failed => line(
            job.error
                .as_deref()
                .filter(|e| !e.trim().is_empty())
                .map_or_else(|| w::EXPORT_FAILED.to_owned(), w::studio_said),
            Tone::Bad,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::engine_time;

    fn form() -> Form {
        Form {
            model: " unsloth/Qwen3-0.6B ".to_owned(),
            dataset: "/home/trader/data/fills.parquet".to_owned(),
            ..Form::default()
        }
    }

    #[test]
    fn an_empty_field_leaves_it_to_studio() {
        let checked = check_form(&form()).expect("checks");
        assert_eq!(checked.model, "unsloth/Qwen3-0.6B");
        assert_eq!(checked.method, Method::Lora);
        assert_eq!(
            (checked.epochs, checked.learning_rate, checked.batch_size),
            (None, None, None)
        );
        assert_eq!((checked.lora_r, checked.lora_alpha), (None, None));
    }

    #[test]
    fn fields_take_studios_ranges() {
        let mut f = form();
        f.set(Field::Epochs, "3");
        f.set(Field::LearningRate, "1e-4");
        f.set(Field::BatchSize, "4096");
        f.set(Field::SeqLength, "4,096");
        f.set(Field::LoraR, "16384");
        f.set(Field::LoraAlpha, "32768");
        let checked = check_form(&f).expect("checks");
        assert_eq!(checked.epochs, Some(3));
        assert_eq!(checked.learning_rate.as_deref(), Some("1e-4"));
        assert_eq!(checked.batch_size, Some(4096));
        assert_eq!(checked.seq_length, Some(4096));
        assert_eq!(
            (checked.lora_r, checked.lora_alpha),
            (Some(16_384), Some(32_768))
        );

        for (field, text) in [
            (Field::Epochs, "1001"),
            (Field::BatchSize, "0"),
            (Field::BatchSize, "4097"),
            (Field::GradAccum, "two"),
            (Field::SeqLength, "2000001"),
            (Field::MaxSteps, "1000001"),
            (Field::LoraR, "0"),
            (Field::LoraAlpha, "32769"),
            (Field::Epochs, "-1"),
        ] {
            let mut f = form();
            f.set(field, text);
            assert_eq!(
                check_form(&f),
                Err(FormProblem::OutOfRange(field)),
                "{text}"
            );
        }
        for text in ["0", "1", "1.5", "abc", "-2e-4", "NaN", "inf"] {
            let mut f = form();
            f.set(Field::LearningRate, text);
            assert_eq!(check_form(&f), Err(FormProblem::LearningRate), "{text}");
        }
        let mut f = form();
        f.set(Field::MaxSteps, "0");
        assert_eq!(check_form(&f).expect("checks").max_steps, Some(0));
    }

    #[test]
    fn the_lora_fields_are_left_out_of_a_full_fine_tune() {
        let mut f = form();
        f.method = Method::Full;
        f.set(Field::LoraR, "99999");
        let checked = check_form(&f).expect("checks");
        assert_eq!(checked.lora_r, None);
        assert_eq!(Method::Full.load_in_4bit(false), Some(false));
    }

    #[test]
    fn a_decision_model_trains_in_16_bit() {
        let mut f = form();
        f.decision = true;
        f.method = Method::Qlora;
        assert_eq!(check_form(&f), Err(FormProblem::QloraDecision));
        assert!(!Method::Qlora.allowed(true));
        assert!(Method::Lora.allowed(true) && Method::Full.allowed(true));
        // Sent as nothing, so Studio takes the recipe's and is never told
        // 4-bit, which it refuses.
        assert_eq!(Method::Lora.load_in_4bit(true), None);
        assert_eq!(Method::Qlora.load_in_4bit(false), Some(true));
        assert_eq!(Method::Lora.load_in_4bit(false), Some(false));
        assert_eq!(Field::Epochs.placeholder(true), w::FROM_RECIPE);
        assert_eq!(Field::Epochs.placeholder(false), "1");
        assert_eq!(Field::LearningRate.placeholder(false), "2e-4");
        assert_eq!(Field::SeqLength.placeholder(false), "2048");
        assert_eq!(Field::LoraR.placeholder(false), "16");
    }

    #[test]
    fn the_dataset_must_be_a_type_studio_takes() {
        for (path, ok) in [
            ("/data/a.parquet", Some("parquet")),
            ("C:\\data\\b.JSONL", Some("jsonl")),
            ("c.json", Some("json")),
            ("d.csv", Some("csv")),
            ("e.txt", None),
            (".parquet", None),
            ("noext", None),
        ] {
            assert_eq!(dataset_type(path), ok, "{path}");
        }
        let mut f = form();
        f.dataset = "/data/notes.txt".to_owned();
        assert_eq!(check_form(&f), Err(FormProblem::DatasetType));
        f.dataset = "  ".to_owned();
        assert_eq!(check_form(&f), Err(FormProblem::NoDataset));
        f.model.clear();
        assert_eq!(check_form(&f), Err(FormProblem::NoModel));
    }

    #[test]
    fn the_status_line_goes_by_reach_then_work_then_the_run() {
        let mut status = TrainStatus::default();
        assert_eq!(status_line(&status).text, w::NOT_CONNECTED);
        status.reach = Reach::Ready;
        assert_eq!(status_line(&status).text, w::READY);
        status.activity = Activity::Uploading;
        assert_eq!(status_line(&status).text, w::UPLOADING);
        status.activity = Activity::Idle;
        status.phase = Phase::Training;
        status.message = Some("Training model...".to_owned());
        let line = status_line(&status);
        assert_eq!(line.text, "Training. Training model...");
        assert_eq!(line.tone, Tone::Good);
        status.problem = Some(Problem::StudioSaid("Training already active".to_owned()));
        assert_eq!(
            status_line(&status).text,
            "Unsloth Studio said: Training already active."
        );
    }

    #[test]
    fn one_run_at_a_time() {
        let mut status = TrainStatus {
            reach: Reach::Ready,
            ..TrainStatus::default()
        };
        let b = buttons(&status);
        assert!(b.start && !b.stop && b.refresh && b.edit);
        status.phase = Phase::Training;
        let b = buttons(&status);
        assert!(!b.start && b.stop && !b.edit);
        status.activity = Activity::Stopping;
        assert!(!buttons(&status).stop);
        status = TrainStatus {
            reach: Reach::Ready,
            phase: Phase::Completed,
            ..TrainStatus::default()
        };
        assert!(buttons(&status).start);
        status.reach = Reach::NotConnected;
        let b = buttons(&status);
        assert!(!b.start && !b.stop && !b.refresh);
    }

    #[test]
    fn progress_reads_as_a_line() {
        let progress = Progress {
            step: 12,
            total_steps: 60,
            loss: Some(1.234_56),
            percent: 20.0,
            epoch: Some(0.2),
            eta_seconds: Some(250.0),
        };
        assert_eq!(
            progress_line(&progress),
            "Step 12 of 60 · loss 1.2346 · epoch 0.20 · 20% · about 4 min 10 s left"
        );
        assert!((progress_fraction(&progress) - 0.2).abs() < 1e-6);
        let preparing = Progress::default();
        assert_eq!(progress_line(&preparing), "Step 0 of ?");
        assert!(progress_fraction(&preparing).abs() < f32::EPSILON);
        assert_eq!(w::duration(3900), "1 h 05 min");
        assert_eq!(w::duration(40), "40 s");
    }

    #[test]
    fn the_loss_chart_spans_its_range() {
        let chart = loss_chart(&[2.0, f64::NAN, 1.0, 1.5]);
        assert_eq!(chart.points, vec![(0.0, 1.0), (0.5, 0.0), (1.0, 0.5)]);
        assert_eq!(chart.low.as_deref(), Some("1.0000"));
        assert_eq!(chart.high.as_deref(), Some("2.0000"));
        assert_eq!(loss_chart(&[]), LossChart::default());
        assert_eq!(loss_chart(&[0.7]).points, vec![(0.0, 0.5)]);
    }

    #[test]
    fn hardware_reads_with_and_without_a_gpu() {
        let lines = hardware_lines(&Hardware {
            available: true,
            backend: "cuda".to_owned(),
            gpus: vec![Gpu {
                name: Some("NVIDIA GeForce RTX 4070".to_owned()),
                busy_percent: Some(45.0),
                used_gb: Some(6.2),
                total_gb: Some(12.0),
                temperature_c: Some(61.0),
                power_w: Some(180.4),
            }],
        });
        let values: Vec<&str> = lines.iter().map(|l| l.value.as_str()).collect();
        assert_eq!(
            values,
            [
                "NVIDIA GeForce RTX 4070 (cuda)",
                "45% busy",
                "6.20 GB of 12.00 GB",
                "61 °C",
                "180 W"
            ]
        );
        let none = hardware_lines(&Hardware {
            available: false,
            backend: "cpu".to_owned(),
            gpus: Vec::new(),
        });
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].tone, Tone::Warn);
        assert!(none[0].value.contains("No GPU"));
    }

    fn run(id: &str, status: RunStatus) -> RunInfo {
        RunInfo {
            id: id.to_owned(),
            status,
            model: "unsloth/Qwen3-0.6B".to_owned(),
            dataset: "fills.parquet".to_owned(),
            started: None,
            duration_seconds: None,
            final_loss: None,
            error: None,
            can_resume: false,
            has_files: true,
        }
    }

    fn ready() -> TrainStatus {
        TrainStatus {
            reach: Reach::Ready,
            ..TrainStatus::default()
        }
    }

    #[test]
    fn past_runs_read_in_ist() {
        let rows = run_rows(
            &ready(),
            &[
                RunInfo {
                    started: engine_time("2026-12-14T04:30:12.345678+00:00"),
                    duration_seconds: Some(725.0),
                    final_loss: Some(0.812_34),
                    ..run("run-2", RunStatus::Completed)
                },
                RunInfo {
                    error: Some("CUDA out of memory.".to_owned()),
                    ..run("run-1", RunStatus::Error)
                },
            ],
            false,
        );
        assert_eq!(rows[0].title, "unsloth/Qwen3-0.6B · fills.parquet");
        assert_eq!(rows[0].state, w::COMPLETED);
        assert_eq!(
            rows[0].detail,
            "14 Dec 2026, 10:00 IST · took 12 min 05 s · final loss 0.8123"
        );
        assert_eq!(rows[1].tone, Tone::Bad);
        assert_eq!(rows[1].detail, "Unsloth Studio said: CUDA out of memory.");
        // A finished run with its files exports; a failed one does not.
        assert!(rows[0].actions.export && rows[0].actions.delete);
        assert!(!rows[1].actions.export && !rows[1].actions.resume);
    }

    #[test]
    fn resume_and_export_wait_for_the_lock_a_run_and_each_other() {
        let stopped = RunInfo {
            can_resume: true,
            ..run("run-3", RunStatus::Stopped)
        };
        let mut status = ready();
        let free = run_actions(&status, &stopped, false);
        assert!(free.resume && free.export && free.delete);
        // An export going: nothing else that loads a model, and no delete.
        let busy = run_actions(&status, &stopped, true);
        assert!(!busy.resume && !busy.export && !busy.delete);
        // In market hours the run can still be deleted, not resumed or
        // exported, and no new run starts.
        status.locked = true;
        let locked = run_actions(&status, &stopped, false);
        assert!(!locked.resume && !locked.export && locked.delete);
        assert!(!buttons(&status).start);
        assert_eq!(status_line(&status).text, w::LOCKED);
        // A run going: nothing.
        status.locked = false;
        status.phase = Phase::Training;
        assert_eq!(run_actions(&status, &stopped, false), RunActions::default());
        // A run Studio cannot resume, or one still running, is not offered.
        let running = run("run-4", RunStatus::Running);
        assert_eq!(
            run_actions(&ready(), &running, false),
            RunActions::default()
        );
    }

    #[test]
    fn a_dataset_studio_holds_is_used_without_an_upload() {
        let mut form = form();
        form.dataset.clear();
        form.stored = Some("/s/datasets/recipes/journal_labels".to_owned());
        let checked = check_form(&form).expect("checks");
        assert!(checked.stored);
        assert_eq!(checked.dataset, "/s/datasets/recipes/journal_labels");
        let datasets = [
            StudioDataset {
                id: "3f2a_notes.jsonl".to_owned(),
                label: "notes.jsonl".to_owned(),
                path: "/s/datasets/uploads/3f2a_notes.jsonl".to_owned(),
                upload: true,
                rows: None,
            },
            StudioDataset {
                id: "recipe_journal_labels".to_owned(),
                label: "journal_labels".to_owned(),
                path: "/s/datasets/recipes/journal_labels".to_owned(),
                upload: false,
                rows: Some(12_000),
            },
        ];
        let rows = dataset_rows(&ready(), &datasets, form.stored.as_deref());
        assert_eq!(rows[0].detail, w::UPLOADED);
        assert!(rows[0].can_use && rows[0].can_delete && !rows[0].chosen);
        assert_eq!(rows[1].detail, "From a recipe · 12,000 rows");
        assert!(rows[1].chosen && !rows[1].can_delete);
    }

    #[test]
    fn an_export_reads_as_a_line() {
        let mut job = ExportJob {
            run: "run-3".to_owned(),
            stage: ExportStage::Loading,
            done: 0,
            total: 1,
            folders: Vec::new(),
            error: None,
        };
        assert_eq!(export_line(&job).tone, Tone::Plain);
        job.stage = ExportStage::Done;
        job.folders = vec!["run-3-gguf".to_owned()];
        let done = export_line(&job);
        assert!(done.text.contains("run-3-gguf"), "{}", done.text);
        assert_eq!(done.tone, Tone::Good);
        job.stage = ExportStage::Failed;
        job.error = Some("CUDA out of memory.".to_owned());
        assert_eq!(
            export_line(&job).text,
            "Unsloth Studio said: CUDA out of memory."
        );
        assert!(job.stage.is_over() && !ExportStage::Exporting.is_over());
    }

    #[test]
    fn problems_read_as_sentences() {
        assert_eq!(
            Problem::DatasetTooLarge(500).sentence(),
            "The dataset file is larger than the 500 MB Unsloth Studio takes in one upload."
        );
        assert_eq!(
            Problem::Form(FormProblem::OutOfRange(Field::BatchSize)).sentence(),
            "Enter batch size as a whole number from 1 to 4,096."
        );
    }
}
