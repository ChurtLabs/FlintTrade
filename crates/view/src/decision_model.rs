//! The Studio window's Decision model tab, in words: the models Unsloth
//! Studio's Decision API can serve, which one admits new orders, and what
//! choosing another one means.
//!
//! The desk's entity reads Studio's list and fills [`PickerModel`] and
//! [`PickerState`]; this module turns them into rows and lines. The rules
//! (device, fit, licence, the market-hours lock, the starting choice) are
//! `flinttrade_core::safety::decision_model`'s; nothing here decides
//! whether an order goes.

use flinttrade_core::Decimal;
use flinttrade_core::safety::decision_model::{
    self as rules, Candidate, Fit8Gb, GpuShare, Licence, NoteLimit, RunsOn,
};

use crate::en_in;
use crate::system::{Line, Tone};
use crate::words::decision_model as w;

/// One model, as Studio lists it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PickerModel {
    /// The exact name.
    pub name: String,
    /// The name to show, when Studio gives one.
    pub label: Option<String>,
    /// What it is, when Studio says.
    pub description: Option<String>,
    /// The download, in bytes.
    pub download_bytes: Option<u64>,
    /// Whether Studio can run it here.
    pub available: bool,
    /// Why not.
    pub unavailable_reason: Option<String>,
    /// Whether it is one of the user's own fine-tunes.
    pub fine_tune: bool,
}

/// Where the chosen model stands with the engine, which asks it about each
/// new order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OrdersLink {
    /// Nothing to say: no model in use, or Studio not connected.
    #[default]
    Unknown,
    /// The desk is not signed in to the engine.
    SignedOut,
    /// The engine's Rust order routes are off.
    NotServed,
    /// The engine asks it.
    Ready,
    /// The engine is warming it up.
    WarmingUp,
    /// The engine cannot reach Studio.
    StudioDown,
    /// The engine has it, but it is not ready.
    NotReady,
    /// It could not be handed to the engine.
    Failed,
}

impl OrdersLink {
    /// The engine's code for how its model stands.
    #[must_use]
    pub fn of(state: Option<&str>) -> Self {
        match state {
            Some("ready") => Self::Ready,
            Some("not_ready" | "still_loading") => Self::WarmingUp,
            Some("studio_down") => Self::StudioDown,
            _ => Self::NotReady,
        }
    }

    const fn words(self) -> Option<(&'static str, Tone)> {
        Some(match self {
            Self::Unknown => return None,
            Self::SignedOut => (w::ORDERS_SIGNED_OUT, Tone::Warn),
            Self::NotServed => (w::ORDERS_NOT_SERVED, Tone::Warn),
            Self::Ready => (w::ORDERS_READY, Tone::Good),
            Self::WarmingUp => (w::ORDERS_WARMING_UP, Tone::Warn),
            Self::StudioDown => (w::ORDERS_STUDIO_DOWN, Tone::Bad),
            Self::NotReady => (w::ORDERS_NOT_READY, Tone::Bad),
            Self::Failed => (w::ORDERS_FAILED, Tone::Bad),
        })
    }
}

/// Where the Decision API stands, and what the desk is doing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PickerState {
    /// Whether the desk can reach Studio.
    pub connected: bool,
    /// Whether the Decision API is on.
    pub enabled: bool,
    /// The configured model.
    pub configured: Option<String>,
    /// The model in memory.
    pub loaded: Option<String>,
    /// The model loading.
    pub loading: Option<String>,
    /// Whether this computer has a GPU Studio can use.
    pub gpu_available: bool,
    /// Whether a training run is going in Studio.
    pub training: bool,
    /// Whether a chat model is loaded on the GPU.
    pub chat_on_gpu: bool,
    /// Whether a change is locked now (market hours).
    pub switch_locked: bool,
    /// Whether a read or a change is in flight.
    pub busy: bool,
    /// The configured model's window, in tokens, when its metadata gives
    /// one.
    pub window_tokens: Option<u32>,
    /// Where the model stands with the engine.
    pub orders: OrdersLink,
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerRow {
    /// The exact name, for the Use button.
    pub name: String,
    /// The name to show.
    pub title: String,
    /// The size, `0.85 GB`.
    pub size: String,
    /// Whether it fits an 8 GB graphics card.
    pub fit: (&'static str, Tone),
    /// Where it would run, and whether the GPU is held now.
    pub device: (&'static str, Tone),
    /// Its licence.
    pub licence: (String, Tone),
    /// Its state: In use, Loaded, Available, Cannot run here.
    pub state: (&'static str, Tone),
    /// More about it: Studio's description, or why it cannot run.
    pub detail: Option<String>,
    /// Whether it is the decision model now.
    pub chosen: bool,
    /// Whether Use this model is live.
    pub can_use: bool,
}

/// The size in GB, two places, en-IN grouping.
fn size(bytes: Option<u64>) -> String {
    bytes.map_or_else(
        || w::SIZE_UNKNOWN.to_owned(),
        |bytes| {
            let gb = Decimal::from(bytes) / Decimal::from(1_000_000_000_u64);
            w::size_gb(&en_in::number(gb, 2))
        },
    )
}

const fn fit_word(fit: Fit8Gb) -> (&'static str, Tone) {
    match fit {
        Fit8Gb::Fits => (w::FITS, Tone::Good),
        Fit8Gb::Tight => (w::TIGHT, Tone::Warn),
        Fit8Gb::DoesNotFit => (w::TOO_BIG, Tone::Bad),
        Fit8Gb::AppleOnly => (w::APPLE_ONLY, Tone::Bad),
        Fit8Gb::Unknown => (w::FIT_UNKNOWN, Tone::Plain),
    }
}

/// Where a model would run, and whether the GPU is held now.
#[must_use]
pub fn device_word(name: &str, state: &PickerState) -> (&'static str, Tone) {
    let device = rules::device_for(name, state.gpu_available);
    match rules::gpu_share(device, state.training, state.chat_on_gpu) {
        GpuShare::NotOnGpu => (w::ON_CPU, Tone::Good),
        GpuShare::Free => (w::ON_GPU, Tone::Plain),
        GpuShare::BlockedByTraining => (w::GPU_TRAINING, Tone::Bad),
        GpuShare::SharedWithChat => (w::GPU_CHAT, Tone::Warn),
    }
}

fn licence_word(name: &str) -> (String, Tone) {
    match rules::licence_of(name) {
        Licence::NonCommercial(licence) => (w::non_commercial(licence), Tone::Warn),
        Licence::NotMarked => (w::LICENCE_NOT_MARKED.to_owned(), Tone::Plain),
    }
}

/// The list's rows: the model in use first, then Laya, then the rest by
/// name, with the models Studio cannot run here last.
#[must_use]
pub fn picker_rows(models: &[PickerModel], state: &PickerState) -> Vec<PickerRow> {
    let chosen = |m: &PickerModel| state.enabled && state.configured.as_deref() == Some(&m.name);
    let mut sorted: Vec<&PickerModel> = models.iter().collect();
    sorted.sort_by(|a, b| {
        (!a.available, !chosen(a), !rules::is_laya(&a.name), &a.name).cmp(&(
            !b.available,
            !chosen(b),
            !rules::is_laya(&b.name),
            &b.name,
        ))
    });
    sorted
        .into_iter()
        .map(|model| {
            let is_chosen = chosen(model);
            let state_word = if !model.available {
                (w::UNAVAILABLE, Tone::Bad)
            } else if is_chosen && state.loaded.as_deref() == Some(&model.name) {
                (w::IN_USE, Tone::Good)
            } else if is_chosen && state.loading.as_deref() == Some(&model.name) {
                (w::LOADING, Tone::Plain)
            } else if is_chosen {
                (w::NOT_LOADED, Tone::Warn)
            } else {
                (w::AVAILABLE, Tone::Plain)
            };
            let detail = if model.available {
                model
                    .description
                    .clone()
                    .or_else(|| model.fine_tune.then(|| w::OWN_MODEL.to_owned()))
            } else {
                model.unavailable_reason.clone()
            };
            PickerRow {
                name: model.name.clone(),
                title: model.label.clone().unwrap_or_else(|| model.name.clone()),
                size: size(model.download_bytes),
                fit: fit_word(rules::fit_8gb(&model.name, model.download_bytes)),
                device: device_word(&model.name, state),
                licence: licence_word(&model.name),
                state: state_word,
                detail,
                chosen: is_chosen,
                can_use: state.connected
                    && !state.busy
                    && !state.switch_locked
                    && model.available
                    && !is_chosen,
            }
        })
        .collect()
}

/// The model chosen when none is: Laya, never a non-commercial model.
#[must_use]
pub fn starting_choice(models: &[PickerModel]) -> Option<String> {
    let candidates: Vec<Candidate<'_>> = models
        .iter()
        .map(|m| Candidate {
            name: &m.name,
            available: m.available,
        })
        .collect();
    rules::starting_choice(&candidates).map(str::to_owned)
}

/// The lines about the model in use: which, where it runs, its note limit
/// and what Live needs.
#[must_use]
pub fn picker_lines(models: &[PickerModel], state: &PickerState) -> Vec<Line> {
    lines_of(models, state)
        .into_iter()
        .map(|(label, value, tone)| Line {
            label,
            value,
            detail: None,
            tone,
        })
        .collect()
}

fn lines_of(models: &[PickerModel], state: &PickerState) -> Vec<(&'static str, String, Tone)> {
    let mut lines = Vec::with_capacity(5);
    let chosen = state.configured.as_deref().filter(|_| state.enabled);
    let Some(name) = chosen else {
        lines.push((w::CHOSEN, w::NONE_CHOSEN.to_owned(), Tone::Bad));
        lines.push((w::CHOSEN, w::API_OFF.to_owned(), Tone::Bad));
        if let Some(start) = starting_choice(models) {
            lines.push((w::STARTING, start, Tone::Plain));
        }
        return lines;
    };
    let title = models
        .iter()
        .find(|m| m.name == name)
        .and_then(|m| m.label.clone())
        .unwrap_or_else(|| name.to_owned());
    let state_word = if state.loaded.as_deref() == Some(name) {
        w::LOADED
    } else if state.loading.as_deref() == Some(name) {
        w::LOADING
    } else {
        w::NOT_LOADED
    };
    lines.push((w::CHOSEN, w::chosen(&title, state_word), Tone::Plain));
    if let Some((words, tone)) = state.orders.words() {
        lines.push((w::ORDERS, words.to_owned(), tone));
    }
    let (device, tone) = device_word(name, state);
    lines.push((w::CHOSEN, device.to_owned(), tone));
    match state.window_tokens {
        Some(window) => {
            let limit = NoteLimit::of_window(window);
            lines.push((
                w::NOTE_LIMIT,
                w::note_limit(
                    &en_in::quantity(i64::from(limit.max_note_chars())),
                    &en_in::quantity(i64::from(window)),
                ),
                Tone::Plain,
            ));
        }
        None => lines.push((w::NOTE_LIMIT, w::NOTE_LIMIT_UNKNOWN.to_owned(), Tone::Warn)),
    }
    if let Licence::NonCommercial(licence) = rules::licence_of(name) {
        lines.push((w::CHOSEN, w::non_commercial(licence), Tone::Warn));
    }
    // Only the Laya folder FlintTrade hashed itself can ever be checked;
    // Studio names no file for any other model.
    let live = if name.starts_with(rules::VERIFIED_LAYA_PREFIX) {
        w::REQUALIFY
    } else {
        w::LIVE_UNVERIFIED
    };
    lines.push((w::LIVE, live.to_owned(), Tone::Warn));
    lines
}

/// The device a model runs on, as Studio names it.
#[must_use]
pub fn device_code(name: &str, gpu_available: bool) -> &'static str {
    match rules::device_for(name, gpu_available) {
        RunsOn::Cpu => "cpu",
        RunsOn::Gpu => "gpu",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str, bytes: Option<u64>, available: bool) -> PickerModel {
        PickerModel {
            name: name.to_owned(),
            download_bytes: bytes,
            available,
            ..PickerModel::default()
        }
    }

    fn list() -> Vec<PickerModel> {
        vec![
            model("openjev", Some(28_000_000_000), true),
            model("d1-2b", Some(2_000_000_000), true),
            model("laya-english", Some(846_000_000), true),
            model("clef-omni", None, false),
            model("laya-multilingual", Some(678_000_000), true),
            model("bespoke-nimble-9b-v3", Some(9_500_000_000), true),
        ]
    }

    fn connected() -> PickerState {
        PickerState {
            connected: true,
            enabled: true,
            configured: Some("laya-english".to_owned()),
            loaded: Some("laya-english".to_owned()),
            gpu_available: true,
            ..PickerState::default()
        }
    }

    #[test]
    fn the_engines_word_on_the_model_is_one_line() {
        let orders = |link| {
            let state = PickerState {
                orders: link,
                ..connected()
            };
            picker_lines(&list(), &state)
                .into_iter()
                .find(|line| line.label == w::ORDERS)
                .map(|line| (line.value, line.tone))
        };
        assert_eq!(orders(OrdersLink::Unknown), None);
        assert_eq!(
            orders(OrdersLink::of(Some("ready"))),
            Some((w::ORDERS_READY.to_owned(), Tone::Good))
        );
        assert_eq!(OrdersLink::of(Some("still_loading")), OrdersLink::WarmingUp);
        assert_eq!(OrdersLink::of(Some("studio_down")), OrdersLink::StudioDown);
        // A code this desk does not know is never read as ready.
        for state in [Some("gpu_busy"), Some("new_code"), None] {
            assert_eq!(OrdersLink::of(state), OrdersLink::NotReady);
        }
    }

    #[test]
    fn the_model_in_use_comes_first_then_laya_and_unavailable_last() {
        let rows = picker_rows(&list(), &connected());
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "laya-english",
                "laya-multilingual",
                "bespoke-nimble-9b-v3",
                "d1-2b",
                "openjev",
                "clef-omni"
            ]
        );
        assert_eq!(rows[0].state, (w::IN_USE, Tone::Good));
        assert!(rows[0].chosen);
        assert!(!rows[0].can_use);
        assert_eq!(rows[0].size, "0.85 GB");
        assert_eq!(rows[0].device, (w::ON_CPU, Tone::Good));
        assert!(rows[1].can_use);
        assert_eq!(rows[5].state, (w::UNAVAILABLE, Tone::Bad));
        assert!(!rows[5].can_use);
        assert_eq!(rows[4].size, "28.00 GB");
    }

    #[test]
    fn non_commercial_models_show_their_licence_and_are_never_the_start() {
        let rows = picker_rows(&list(), &connected());
        let nc = rows.iter().find(|r| r.name == "openjev").unwrap();
        assert!(nc.licence.0.contains("CC BY-NC 4.0"), "{:?}", nc.licence);
        assert_eq!(nc.licence.1, Tone::Warn);
        assert_eq!(nc.fit, (w::TOO_BIG, Tone::Bad));
        let only_nc = vec![model("openjev", None, true)];
        assert_eq!(starting_choice(&only_nc), None);
        assert_eq!(starting_choice(&list()).as_deref(), Some("laya-english"));
    }

    #[test]
    fn a_gpu_model_shows_when_training_blocks_it() {
        let mut state = connected();
        state.training = true;
        let rows = picker_rows(&list(), &state);
        let d1 = rows.iter().find(|r| r.name == "d1-2b").unwrap();
        assert_eq!(d1.device, (w::GPU_TRAINING, Tone::Bad));
        let laya = rows.iter().find(|r| r.name == "laya-english").unwrap();
        assert_eq!(laya.device, (w::ON_CPU, Tone::Good));
        state.training = false;
        state.chat_on_gpu = true;
        let rows = picker_rows(&list(), &state);
        let d1 = rows.iter().find(|r| r.name == "d1-2b").unwrap();
        assert_eq!(d1.device, (w::GPU_CHAT, Tone::Warn));
        assert_eq!(device_code("d1-2b", true), "gpu");
        assert_eq!(device_code("laya-english", true), "cpu");
    }

    #[test]
    fn nothing_can_be_chosen_in_market_hours_or_while_busy() {
        for change in [
            |s: &mut PickerState| s.switch_locked = true,
            |s: &mut PickerState| s.busy = true,
            |s: &mut PickerState| s.connected = false,
        ] {
            let mut state = connected();
            change(&mut state);
            assert!(picker_rows(&list(), &state).iter().all(|r| !r.can_use));
        }
    }

    #[test]
    fn the_lines_give_the_note_limit_from_the_model_and_keep_live_closed() {
        let mut state = connected();
        state.window_tokens = Some(512);
        let lines = lines_of(&list(), &state);
        assert!(
            lines.iter().any(|(l, v, _)| *l == w::NOTE_LIMIT
                && v == "About 1,056 characters (a 512-token window)"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|(l, _, t)| *l == w::LIVE && *t == Tone::Warn)
        );
        state.window_tokens = None;
        let lines = lines_of(&list(), &state);
        assert!(
            lines
                .iter()
                .any(|(l, v, _)| *l == w::NOTE_LIMIT && v == w::NOTE_LIMIT_UNKNOWN)
        );
        state.enabled = false;
        let lines = lines_of(&list(), &state);
        assert_eq!(lines[0].1, w::NONE_CHOSEN);
        assert!(
            lines
                .iter()
                .any(|(l, v, _)| *l == w::STARTING && v == "laya-english")
        );
    }
}
