//! The decision model's rules: which model may admit new orders, when it
//! may be changed, and what a new order is refused with.
//!
//! The decision model reads an order's free-text note through Unsloth
//! Studio's Decision API and answers typed questions about it. Any model
//! the API serves can be the decision model, including the user's own
//! fine-tuned ones; Laya is only the starting choice ([`starting_choice`]).
//! The note limit, the device and the pin belong to the chosen model.
//!
//! These rules only ever make the order path stricter. They decide nothing
//! for an exit, a reduce-only order, the square-off or the kill switch:
//! [`OrderPath::needs_decision_model`] is false for those, and
//! [`admit_new_order`] lets them through before it looks at the model at
//! all, so a closing order never depends on Studio.
//!
//! For a new order, in Practice as in Live:
//!
//! - Studio down, the Decision API off, the key refused, the model not
//!   loaded or still loading, another model configured or answering, or a
//!   load that failed: refused, with a code per cause ([`Refusal`]).
//! - Files that do not match the pinned digest: refused.
//! - A note longer than the chosen model's window: refused (that order
//!   only; the model stays up).
//!
//! And for Live on top of that:
//!
//! - Files FlintTrade could not hash itself: refused. Studio's answers carry
//!   no revision or digest on any route, so a model Studio downloads is
//!   never verifiable; only a folder FlintTrade hashed and handed to Studio
//!   is ([`DigestCheck`]).
//! - A model whose window is not known: refused, since FlintTrade cannot
//!   then show that the model reads the whole note.
//! - No Live qualification for exactly this model, digest, device, runtime,
//!   Studio release and policy version ([`Qualification`]): refused. A
//!   changed model must pass the existing Live qualification again.
//!
//! The model may be changed only outside market hours ([`switch_allowed`]):
//! any change in Studio unloads the model, and a change needs a new Live
//! qualification. Each answer's model name is checked against the pinned
//! one ([`check_answer_model`]).
//!
//! Codes, not text: the desk and the engine word them.

use time::Duration;

use crate::ist::IstDateTime;
use crate::safety::gate::Mode;
use crate::session::{Calendar, Instrument, Venue};

/// The order paths, as far as the decision model is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrderPath {
    /// A new order that may add risk: the decision model admits it.
    NewOrder,
    /// Closing a position.
    Exit,
    /// An order that only reduces a position.
    ReduceOnly,
    /// The intraday square-off.
    SquareOff,
    /// The kill switch and its emergency reducing writes.
    KillSwitch,
}

impl OrderPath {
    /// Whether the path asks the decision model. Only a new order does:
    /// closing and the kill switch never depend on the Decision API.
    #[must_use]
    pub const fn needs_decision_model(self) -> bool {
        matches!(self, Self::NewOrder)
    }
}

/// Where the decision model stands, from Studio's settings, the last
/// warm-up and the last decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelState {
    /// Nothing answers at Studio's address, or it timed out.
    StudioDown,
    /// The Decision API is turned off in Studio.
    ApiOff,
    /// Studio refused the order path's key.
    KeyRefused,
    /// Configured but not loaded, or no warm-up decision has come back yet.
    NotReady,
    /// Loading, downloading or reloading.
    StillLoading,
    /// Another model is configured, or answered.
    WrongModel,
    /// The GPU is busy with training or chat (a model on the GPU only).
    GpuBusy,
    /// The load failed, or Studio answered in a way that cannot be read.
    Failed,
    /// Loaded on the model's own device, and a warm-up decision named it.
    Ready,
}

/// What FlintTrade knows of the chosen model's files.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DigestCheck {
    /// FlintTrade hashed every file itself and handed the folder to Studio
    /// on this computer; the sha256 of the weights file.
    Verified {
        /// The weights file's sha256, lower-case hex.
        sha256: String,
    },
    /// The files do not match the pin.
    Mismatch,
    /// FlintTrade could not hash the files: Studio downloaded them itself,
    /// or runs on another machine. Studio reports no digest.
    Unverifiable,
}

/// A Live qualification, for exactly one binding of model and runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Qualification {
    /// The model's exact name in Studio.
    pub model: String,
    /// The weights file's sha256.
    pub sha256: String,
    /// `cpu` or `gpu`.
    pub device: String,
    /// The runtime: `pytorch`, `llama.cpp`, `mlx`.
    pub backend: String,
    /// Studio's release.
    pub studio_version: String,
    /// The decision policy's version.
    pub policy_version: u32,
}

/// The chosen model's note limit: its window in tokens, and the tokens
/// FlintTrade's own questions and the order's side take from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NoteLimit {
    /// The window, question included, as the model's metadata gives it.
    pub window_tokens: u32,
    /// Tokens kept for the questions and the order's side.
    pub reserved_tokens: u32,
}

impl NoteLimit {
    /// Characters counted as one token: three, fewer than the four a token
    /// usually holds, so the estimate errs towards refusing.
    pub const CHARS_PER_TOKEN: u32 = 3;

    /// Tokens kept for FlintTrade's three A/B questions and the order's
    /// side, when the caller has no count of its own.
    pub const QUESTION_RESERVE: u32 = 160;

    /// A window with the usual reserve.
    #[must_use]
    pub const fn of_window(window_tokens: u32) -> Self {
        Self {
            window_tokens,
            reserved_tokens: Self::QUESTION_RESERVE,
        }
    }

    /// The longest note, in characters, the model surely reads whole; 0
    /// when the reserve fills the window.
    #[must_use]
    pub const fn max_note_chars(self) -> u32 {
        self.window_tokens
            .saturating_sub(self.reserved_tokens)
            .saturating_mul(Self::CHARS_PER_TOKEN)
    }

    /// Whether `note` fits.
    #[must_use]
    pub fn fits(self, note: &str) -> bool {
        u32::try_from(note.chars().count()).is_ok_and(|n| n <= self.max_note_chars())
    }
}

/// Why a new order was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// Studio is not running or did not answer.
    StudioDown,
    /// The Decision API is off.
    DecisionApiOff,
    /// Studio refused the order path's key.
    KeyRefused,
    /// The model is not loaded yet, or no warm-up has come back.
    ModelNotReady,
    /// The model is still loading.
    StillLoading,
    /// Another model is configured, or answered.
    WrongModel,
    /// The GPU is busy, for a model on the GPU.
    GpuBusy,
    /// The model failed.
    ModelFailed,
    /// The model's files do not match the pin.
    DigestMismatch,
    /// The note is longer than the model's window.
    NoteTooLong,
    /// Live: FlintTrade could not verify the model's files.
    DigestUnverified,
    /// Live: the model's window is not known.
    NoteLimitUnknown,
    /// Live: no Live qualification for this exact model and runtime.
    NotQualified,
}

impl Refusal {
    /// A stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::StudioDown => "decision_model_studio_down",
            Self::DecisionApiOff => "decision_model_api_off",
            Self::KeyRefused => "decision_model_key_refused",
            Self::ModelNotReady => "decision_model_not_ready",
            Self::StillLoading => "decision_model_still_loading",
            Self::WrongModel => "decision_model_wrong_model",
            Self::GpuBusy => "decision_model_gpu_busy",
            Self::ModelFailed => "decision_model_failed",
            Self::DigestMismatch => "decision_model_digest_mismatch",
            Self::NoteTooLong => "decision_model_note_too_long",
            Self::DigestUnverified => "decision_model_digest_unverified",
            Self::NoteLimitUnknown => "decision_model_note_limit_unknown",
            Self::NotQualified => "decision_model_not_qualified",
        }
    }

    /// Whether this means the decision model is down (new orders stop
    /// until it is ready), rather than a refusal of this one order or of
    /// Live alone.
    #[must_use]
    pub const fn is_down(self) -> bool {
        matches!(
            self,
            Self::StudioDown
                | Self::DecisionApiOff
                | Self::KeyRefused
                | Self::ModelNotReady
                | Self::StillLoading
                | Self::WrongModel
                | Self::GpuBusy
                | Self::ModelFailed
                | Self::DigestMismatch
        )
    }

    /// Whether only Live is refused, and Practice may go on.
    #[must_use]
    pub const fn live_only(self) -> bool {
        matches!(
            self,
            Self::DigestUnverified | Self::NoteLimitUnknown | Self::NotQualified
        )
    }
}

/// What a new order is admitted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Admission<'a> {
    /// The order's path.
    pub path: OrderPath,
    /// Practice or Live.
    pub mode: Mode,
    /// Where the model stands.
    pub state: ModelState,
    /// What FlintTrade knows of its files.
    pub digest: &'a DigestCheck,
    /// Its note limit, when its metadata gives one.
    pub note_limit: Option<NoteLimit>,
    /// The order's note.
    pub note: &'a str,
    /// Whether [`live_qualified`] holds for the model as it runs now.
    pub live_qualified: bool,
}

/// Whether the decision model's state lets the order go on to the decision
/// itself. Exits, reduce-only orders, the square-off and the kill switch
/// always pass, whatever the model's state.
///
/// # Errors
///
/// The first [`Refusal`] that applies, in the order of the module's rules.
pub fn admit_new_order(admission: &Admission<'_>) -> Result<(), Refusal> {
    if !admission.path.needs_decision_model() {
        return Ok(());
    }
    match admission.state {
        ModelState::Ready => {}
        ModelState::StudioDown => return Err(Refusal::StudioDown),
        ModelState::ApiOff => return Err(Refusal::DecisionApiOff),
        ModelState::KeyRefused => return Err(Refusal::KeyRefused),
        ModelState::NotReady => return Err(Refusal::ModelNotReady),
        ModelState::StillLoading => return Err(Refusal::StillLoading),
        ModelState::WrongModel => return Err(Refusal::WrongModel),
        ModelState::GpuBusy => return Err(Refusal::GpuBusy),
        ModelState::Failed => return Err(Refusal::ModelFailed),
    }
    if *admission.digest == DigestCheck::Mismatch {
        return Err(Refusal::DigestMismatch);
    }
    if admission
        .note_limit
        .is_some_and(|limit| !limit.fits(admission.note))
    {
        return Err(Refusal::NoteTooLong);
    }
    if admission.mode == Mode::Live {
        if !matches!(admission.digest, DigestCheck::Verified { .. }) {
            return Err(Refusal::DigestUnverified);
        }
        if admission.note_limit.is_none() {
            return Err(Refusal::NoteLimitUnknown);
        }
        if !admission.live_qualified {
            return Err(Refusal::NotQualified);
        }
    }
    Ok(())
}

/// Whether `record` qualifies the model as it runs now for Live: the same
/// model, digest, device, runtime, Studio release and policy version, and
/// files FlintTrade verified. Any difference needs the Live qualification
/// again.
#[must_use]
pub fn live_qualified(
    record: Option<&Qualification>,
    running: &Qualification,
    digest: &DigestCheck,
) -> bool {
    let DigestCheck::Verified { sha256 } = digest else {
        return false;
    };
    *sha256 == running.sha256 && record == Some(running)
}

/// Checks that a decision was answered by the pinned model, exactly.
///
/// # Errors
///
/// [`Refusal::WrongModel`] for any other name, an alias included.
pub fn check_answer_model(pinned: &str, answered: &str) -> Result<(), Refusal> {
    if !pinned.is_empty() && pinned == answered {
        Ok(())
    } else {
        Err(Refusal::WrongModel)
    }
}

/// The venues whose hours lock a change of decision model: Indian cash
/// and equity derivatives.
pub const SWITCH_LOCK_VENUES: [Venue; 4] = [Venue::Nse, Venue::Bse, Venue::Nfo, Venue::Bfo];

/// How long before a session the lock starts: time to load, warm up and
/// qualify a model before the first order needs it.
pub const SWITCH_LEAD: Duration = Duration::minutes(30);

/// Why the decision model may not be changed now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SwitchRefused {
    /// A session of one of the venues is open, or opens within
    /// [`SWITCH_LEAD`].
    MarketHours,
    /// Studio says the model cannot run here.
    Unavailable,
    /// The model is the one already chosen.
    Unchanged,
}

impl SwitchRefused {
    /// A stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::MarketHours => "decision_model_switch_market_hours",
            Self::Unavailable => "decision_model_switch_unavailable",
            Self::Unchanged => "decision_model_switch_unchanged",
        }
    }
}

/// Whether the model may be changed at `at` (IST): never while a session
/// of `venues` is open, square-off included, nor within [`SWITCH_LEAD`] of
/// one opening. A day the calendar does not know as a holiday counts as a
/// trading day, so a missing holiday only locks more.
///
/// # Errors
///
/// [`SwitchRefused::MarketHours`].
pub fn switch_allowed(
    calendar: &Calendar,
    venues: &[Venue],
    at: IstDateTime,
) -> Result<(), SwitchRefused> {
    let soon = IstDateTime::from_offset(at.as_offset() + SWITCH_LEAD);
    let open = venues.iter().any(|&venue| {
        calendar.session_active(venue, at, &Instrument::SEGMENT)
            || calendar.session_active(venue, soon, &Instrument::SEGMENT)
    });
    if open {
        Err(SwitchRefused::MarketHours)
    } else {
        Ok(())
    }
}

/// A model the user may pick, as Studio lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Candidate<'a> {
    /// Its exact name.
    pub name: &'a str,
    /// Whether Studio says it can run here.
    pub available: bool,
}

/// What a change of model needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SwitchPlan {
    /// The device the new model runs on.
    pub device: RunsOn,
    /// Always true: Live stays closed on the new model until it passes the
    /// Live qualification.
    pub requalify_live: bool,
}

/// Plans a change from `current` to `target` at `at`.
///
/// # Errors
///
/// [`SwitchRefused`] in market hours, for a model Studio cannot run here,
/// and for the model already chosen.
pub fn plan_switch(
    calendar: &Calendar,
    at: IstDateTime,
    current: Option<&str>,
    target: Candidate<'_>,
    gpu_available: bool,
) -> Result<SwitchPlan, SwitchRefused> {
    if current == Some(target.name) {
        return Err(SwitchRefused::Unchanged);
    }
    if !target.available {
        return Err(SwitchRefused::Unavailable);
    }
    switch_allowed(calendar, &SWITCH_LOCK_VENUES, at)?;
    Ok(SwitchPlan {
        device: device_for(target.name, gpu_available),
        requalify_live: true,
    })
}

/// Where a decision model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunsOn {
    /// The processor: training and chat never push it out.
    Cpu,
    /// The graphics card, shared with training and chat.
    Gpu,
}

impl RunsOn {
    /// Studio's word for it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
        }
    }
}

/// The device a model runs on: Laya (Studio's own and the user's Laya
/// fine-tunes) on the processor, where training and chat never push it
/// out; any other model on the GPU when there is one.
#[must_use]
pub fn device_for(name: &str, gpu_available: bool) -> RunsOn {
    if is_laya(name) || !gpu_available {
        RunsOn::Cpu
    } else {
        RunsOn::Gpu
    }
}

/// Whether `name` is a Laya model: Studio's own or a Laya fine-tune.
#[must_use]
pub fn is_laya(name: &str) -> bool {
    name.starts_with("laya-")
}

/// Whether a model on `device` is blocked now: a model on the GPU waits
/// while training holds the GPU, and may be pushed out by a chat model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GpuShare {
    /// On the processor: nothing on the GPU touches it.
    NotOnGpu,
    /// On the GPU, and nothing else holds it.
    Free,
    /// On the GPU, and a training run holds it: decisions wait.
    BlockedByTraining,
    /// On the GPU, beside a chat model that may push it out.
    SharedWithChat,
}

/// How a model on `device` shares the GPU now.
#[must_use]
pub const fn gpu_share(device: RunsOn, training: bool, chat_on_gpu: bool) -> GpuShare {
    match (device, training, chat_on_gpu) {
        (RunsOn::Cpu, _, _) => GpuShare::NotOnGpu,
        (RunsOn::Gpu, true, _) => GpuShare::BlockedByTraining,
        (RunsOn::Gpu, false, true) => GpuShare::SharedWithChat,
        (RunsOn::Gpu, false, false) => GpuShare::Free,
    }
}

/// A model's licence, as far as FlintTrade knows it. Studio's list carries
/// none, so this is FlintTrade's own table from Unsloth's catalog source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Licence {
    /// Marked non-commercial in Unsloth's catalog, with the licence's name.
    NonCommercial(&'static str),
    /// Not marked; the model's own card says.
    NotMarked,
}

/// The models Unsloth's catalog marks non-commercial, with their licence.
/// They are never a default.
pub const NON_COMMERCIAL: [(&str, &str); 2] = [
    ("bespoke-nimble-9b-v3", "CC BY-NC 4.0"),
    ("openjev", "CC BY-NC 4.0"),
];

/// The licence of `name`.
#[must_use]
pub fn licence_of(name: &str) -> Licence {
    NON_COMMERCIAL
        .iter()
        .find(|(model, _)| *model == name)
        .map_or(Licence::NotMarked, |(_, licence)| {
            Licence::NonCommercial(licence)
        })
}

/// The name prefix of the Laya folder FlintTrade hashed and handed to
/// Studio, which Studio lists as a fine-tune.
pub const VERIFIED_LAYA_PREFIX: &str = "laya-ft:flinttrade-laya-";

/// The folder of the Laya checkpoint whose files FlintTrade can check.
pub const PINNED_LAYA_FOLDER: &str = "flinttrade-laya-55cf4c4e";

/// That checkpoint's exact name in Studio.
pub const PINNED_LAYA: &str = "laya-ft:flinttrade-laya-55cf4c4e";

/// The model chosen when none is: Laya. First the Laya folder FlintTrade
/// hashed itself, then Studio's English Laya, then its Multilingual one,
/// each only when Studio can run it. Never a non-commercial model, and
/// never any other model: the user picks those.
#[must_use]
pub fn starting_choice<'a>(models: &[Candidate<'a>]) -> Option<&'a str> {
    let runnable = |name: &str| {
        models
            .iter()
            .find(|m| m.available && m.name == name && licence_of(m.name) == Licence::NotMarked)
    };
    models
        .iter()
        .filter(|m| m.available && m.name.starts_with(VERIFIED_LAYA_PREFIX))
        .map(|m| m.name)
        .min()
        .or_else(|| runnable("laya-english").map(|m| m.name))
        .or_else(|| runnable("laya-multilingual").map(|m| m.name))
}

/// Whether a model fits an 8 GB graphics card, by Unsloth's catalog and
/// its download size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fit8Gb {
    /// Fits.
    Fits,
    /// Fits with a smaller llama.cpp context.
    Tight,
    /// Does not fit.
    DoesNotFit,
    /// Needs Apple Silicon.
    AppleOnly,
    /// No size known.
    Unknown,
}

/// Catalog models by fit on an 8 GB NVIDIA card (Unsloth's catalog source;
/// memory in use is higher than the file, and the default 16,384-token
/// llama.cpp context takes about 4 GB by itself).
const FITS: [&str; 9] = [
    "laya-multilingual",
    "laya-english",
    "laya-typed-decisions",
    "laya-gguf",
    "julia-1",
    "kev-0.8b",
    "d1-omni-600m",
    "d1-2b",
    "d1-omni-2b",
];
const TIGHT: [&str; 3] = ["d1-3b", "kev-4b", "lev"];
const TOO_BIG: [&str; 5] = [
    "kev-9b",
    "bespoke-nimble-9b-v3",
    "clef-flash",
    "clef",
    "openjev",
];
const APPLE_ONLY: [&str; 2] = ["clef-omni", "decider-2b"];

/// The fit of `name`, from the catalog table, else from its download size:
/// up to 2.5 GB fits, up to 5 GB is tight, above that does not fit.
#[must_use]
pub fn fit_8gb(name: &str, download_bytes: Option<u64>) -> Fit8Gb {
    const GB: u64 = 1_000_000_000;
    if FITS.contains(&name) || name.starts_with("laya-ft:") {
        return Fit8Gb::Fits;
    }
    if TIGHT.contains(&name) {
        return Fit8Gb::Tight;
    }
    if TOO_BIG.contains(&name) {
        return Fit8Gb::DoesNotFit;
    }
    if APPLE_ONLY.contains(&name) {
        return Fit8Gb::AppleOnly;
    }
    match download_bytes {
        None => Fit8Gb::Unknown,
        Some(bytes) if bytes <= 5 * GB / 2 => Fit8Gb::Fits,
        Some(bytes) if bytes <= 5 * GB => Fit8Gb::Tight,
        Some(_) => Fit8Gb::DoesNotFit,
    }
}

#[cfg(test)]
mod tests;
