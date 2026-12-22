//! The Studio window's Models tab, in words: a GGUF model's quantisations,
//! whether each fits the graphics card, a download with its progress,
//! loading one for the Assistant, and llama.cpp's updates.
//!
//! The desk's entity reads Studio and fills [`QuantInfo`] and
//! [`ShelfState`]; this module turns them into rows, lines and which
//! buttons are live. An llama.cpp update unloads the chat model, so it is
//! never live in market hours or during a training run. Nothing here
//! places an order.

use flinttrade_core::Decimal;

use crate::en_in;
use crate::system::{Line, Tone};
use crate::words::models as w;

/// Whether a quantisation fits the graphics card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// On the card with room to spare.
    Fits,
    /// Only with part of it on the processor.
    PartlyOnProcessor,
    /// Not even at the shortest context.
    TooBig,
    /// Not known.
    #[default]
    Unknown,
}

/// One quantisation, as Studio lists it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuantInfo {
    /// Its name, such as `Q4_K_M`.
    pub quant: String,
    /// Its size on disk.
    pub size_bytes: u64,
    /// On disk.
    pub downloaded: bool,
    /// Part on disk.
    pub partial: bool,
    /// In memory now.
    pub loaded: bool,
    /// Whether it fits the card.
    pub fit: Fit,
}

/// What the tab is doing with one quantisation.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Job {
    /// Nothing.
    #[default]
    Idle,
    /// Downloading, with the share done when Studio could measure it.
    Downloading {
        /// The quantisation.
        quant: String,
        /// 0 to 1.
        fraction: Option<f64>,
        /// The bytes expected.
        total_bytes: u64,
    },
    /// Stopping a download.
    Cancelling {
        /// The quantisation.
        quant: String,
    },
    /// Loading it.
    Loading {
        /// The quantisation.
        quant: String,
    },
}

impl Job {
    fn quant(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Downloading { quant, .. }
            | Self::Cancelling { quant }
            | Self::Loading { quant } => Some(quant),
        }
    }
}

/// llama.cpp in Studio.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LlamaInfo {
    /// The installed release.
    pub installed: Option<String>,
    /// The newest release.
    pub latest: Option<String>,
    /// A newer one exists.
    pub update_available: bool,
    /// An update or switch is running.
    pub running: bool,
}

/// Where the tab stands.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShelfState {
    /// Whether the desk can reach Studio.
    pub connected: bool,
    /// The repo shown.
    pub repo: Option<String>,
    /// A read is in flight.
    pub reading: bool,
    /// What the tab is doing.
    pub job: Job,
    /// The card's free memory, in GB.
    pub free_gpu_gb: Option<f64>,
    /// llama.cpp.
    pub llama: Option<LlamaInfo>,
    /// Market hours or the half hour before: no update.
    pub update_locked: bool,
    /// A training run holds the card.
    pub training: bool,
}

/// One row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuantRow {
    /// The quantisation.
    pub quant: String,
    /// Its size, `2.50 GB`.
    pub size: String,
    /// Its fit.
    pub fit: (&'static str, Tone),
    /// Its state.
    pub state: (&'static str, Tone),
    /// Download is live.
    pub can_download: bool,
    /// Cancel is live.
    pub can_cancel: bool,
    /// Load is live.
    pub can_load: bool,
}

/// Which of the tab's own buttons are live.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShelfButtons {
    /// Show quantisations and Refresh.
    pub show: bool,
    /// Update llama.cpp.
    pub update_llama: bool,
}

fn gb(bytes: u64) -> String {
    en_in::number(Decimal::from(bytes) / Decimal::from(1_000_000_000_u64), 2)
}

const fn fit_word(fit: Fit) -> (&'static str, Tone) {
    match fit {
        Fit::Fits => (w::FITS, Tone::Good),
        Fit::PartlyOnProcessor => (w::PARTLY_ON_PROCESSOR, Tone::Warn),
        Fit::TooBig => (w::TOO_BIG, Tone::Bad),
        Fit::Unknown => (w::FIT_UNKNOWN, Tone::Plain),
    }
}

/// The rows, in Studio's order.
#[must_use]
pub fn quant_rows(quants: &[QuantInfo], state: &ShelfState) -> Vec<QuantRow> {
    let idle = state.connected && !state.reading && state.job == Job::Idle;
    quants
        .iter()
        .map(|q| {
            let mine = state.job.quant() == Some(q.quant.as_str());
            let status = match &state.job {
                Job::Downloading { .. } if mine => (w::DOWNLOADING, Tone::Warn),
                Job::Cancelling { .. } if mine => (w::CANCELLING, Tone::Warn),
                Job::Loading { .. } if mine => (w::LOADING, Tone::Warn),
                _ if q.loaded => (w::LOADED, Tone::Good),
                _ if q.downloaded => (w::DOWNLOADED, Tone::Good),
                _ if q.partial => (w::PARTLY, Tone::Warn),
                _ => (w::NOT_DOWNLOADED, Tone::Plain),
            };
            QuantRow {
                quant: q.quant.clone(),
                size: w::size_gb(&gb(q.size_bytes)),
                fit: fit_word(q.fit),
                state: status,
                can_download: idle && !q.downloaded,
                can_cancel: state.connected && mine && matches!(state.job, Job::Downloading { .. }),
                can_load: idle
                    && q.downloaded
                    && !q.loaded
                    && !state.training
                    && q.fit != Fit::TooBig,
            }
        })
        .collect()
}

/// The lines over the list: free graphics memory, the download, llama.cpp.
#[must_use]
pub fn shelf_lines(state: &ShelfState) -> Vec<Line> {
    let mut lines = vec![Line {
        label: w::FREE_MEMORY,
        value: state.free_gpu_gb.map_or_else(
            || w::NO_CARD.to_owned(),
            |free| {
                w::size_gb(&en_in::number(
                    Decimal::from_f64_retain(free).unwrap_or_default(),
                    2,
                ))
            },
        ),
        detail: None,
        tone: Tone::Plain,
    }];
    if let Job::Downloading {
        quant,
        fraction,
        total_bytes,
    } = &state.job
    {
        let value = fraction.map_or_else(
            || w::PROGRESS_UNKNOWN.to_owned(),
            |share| {
                let percent =
                    Decimal::from_f64_retain((share * 100.0).clamp(0.0, 100.0)).unwrap_or_default();
                w::progress(&en_in::percent(percent, 0), &gb(*total_bytes))
            },
        );
        lines.push(Line {
            label: w::DOWNLOAD_LINE,
            value,
            detail: Some(quant.clone()),
            tone: Tone::Warn,
        });
    }
    if let Some(llama) = &state.llama {
        let (value, tone) = if llama.running {
            (w::LLAMA_UPDATING.to_owned(), Tone::Warn)
        } else if llama.update_available {
            (
                w::llama_update(
                    llama.installed.as_deref().unwrap_or("?"),
                    llama.latest.as_deref().unwrap_or("?"),
                ),
                Tone::Warn,
            )
        } else {
            (
                llama.installed.clone().map_or_else(
                    || w::LLAMA_CURRENT.to_owned(),
                    |tag| format!("{tag}, {}", w::LLAMA_CURRENT),
                ),
                Tone::Good,
            )
        };
        let detail = if llama.update_available && !llama.running {
            Some(
                if state.update_locked {
                    w::UPDATE_MARKET_HOURS
                } else if state.training {
                    w::UPDATE_TRAINING
                } else {
                    w::UPDATE_DETAIL
                }
                .to_owned(),
            )
        } else {
            None
        };
        lines.push(Line {
            label: w::LLAMA,
            value,
            detail,
            tone,
        });
    }
    lines
}

/// Which of the tab's own buttons are live.
#[must_use]
pub fn shelf_buttons(state: &ShelfState) -> ShelfButtons {
    let idle = state.connected && !state.reading && state.job == Job::Idle;
    ShelfButtons {
        show: idle,
        update_llama: idle
            && !state.update_locked
            && !state.training
            && state
                .llama
                .as_ref()
                .is_some_and(|l| l.update_available && !l.running),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quants() -> Vec<QuantInfo> {
        vec![
            QuantInfo {
                quant: "Q4_K_M".to_owned(),
                size_bytes: 2_497_281_120,
                downloaded: true,
                fit: Fit::Fits,
                ..QuantInfo::default()
            },
            QuantInfo {
                quant: "Q8_0".to_owned(),
                size_bytes: 4_280_405_600,
                partial: true,
                fit: Fit::PartlyOnProcessor,
                ..QuantInfo::default()
            },
            QuantInfo {
                quant: "BF16".to_owned(),
                size_bytes: 8_044_936_192,
                fit: Fit::TooBig,
                ..QuantInfo::default()
            },
        ]
    }

    fn connected() -> ShelfState {
        ShelfState {
            connected: true,
            repo: Some("unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned()),
            free_gpu_gb: Some(7.1),
            ..ShelfState::default()
        }
    }

    #[test]
    fn rows_say_size_fit_and_state_and_offer_only_live_acts() {
        let rows = quant_rows(&quants(), &connected());
        assert_eq!(rows[0].size, "2.50 GB");
        assert_eq!(rows[0].fit, (w::FITS, Tone::Good));
        assert_eq!(rows[0].state, (w::DOWNLOADED, Tone::Good));
        assert!(rows[0].can_load && !rows[0].can_download);
        assert_eq!(rows[1].state, (w::PARTLY, Tone::Warn));
        assert!(rows[1].can_download && !rows[1].can_load);
        assert_eq!(rows[2].fit, (w::TOO_BIG, Tone::Bad));
        assert!(rows.iter().all(|r| !r.can_cancel));
    }

    #[test]
    fn a_download_locks_the_other_acts_and_can_be_cancelled() {
        let state = ShelfState {
            job: Job::Downloading {
                quant: "Q8_0".to_owned(),
                fraction: Some(0.54),
                total_bytes: 4_280_405_600,
            },
            ..connected()
        };
        let rows = quant_rows(&quants(), &state);
        assert_eq!(rows[1].state, (w::DOWNLOADING, Tone::Warn));
        assert!(rows[1].can_cancel);
        assert!(!rows[0].can_load && !rows[2].can_download);
        let lines = shelf_lines(&state);
        assert_eq!(lines[1].value, "54% of 4.28 GB");
        assert_eq!(lines[1].detail.as_deref(), Some("Q8_0"));
        assert!(!shelf_buttons(&state).show);
    }

    #[test]
    fn nothing_loads_during_training() {
        let state = ShelfState {
            training: true,
            ..connected()
        };
        assert!(!quant_rows(&quants(), &state)[0].can_load);
    }

    #[test]
    fn an_llama_update_waits_for_market_hours_and_training_to_end() {
        let llama = LlamaInfo {
            installed: Some("b7400".to_owned()),
            latest: Some("b7466".to_owned()),
            update_available: true,
            running: false,
        };
        let open = ShelfState {
            llama: Some(llama.clone()),
            ..connected()
        };
        assert!(shelf_buttons(&open).update_llama);
        let lines = shelf_lines(&open);
        assert_eq!(lines[1].value, "b7400, b7466 available");
        assert_eq!(lines[1].detail.as_deref(), Some(w::UPDATE_DETAIL));

        let locked = ShelfState {
            update_locked: true,
            ..open.clone()
        };
        assert!(!shelf_buttons(&locked).update_llama);
        assert_eq!(
            shelf_lines(&locked)[1].detail.as_deref(),
            Some(w::UPDATE_MARKET_HOURS)
        );
        let training = ShelfState {
            training: true,
            ..open
        };
        assert!(!shelf_buttons(&training).update_llama);
        assert_eq!(
            shelf_lines(&training)[1].detail.as_deref(),
            Some(w::UPDATE_TRAINING)
        );
    }

    #[test]
    fn free_memory_reads_in_gb_or_says_it_is_not_known() {
        assert_eq!(shelf_lines(&connected())[0].value, "7.10 GB");
        let none = ShelfState {
            free_gpu_gb: None,
            ..connected()
        };
        assert_eq!(shelf_lines(&none)[0].value, w::NO_CARD);
        assert!(!shelf_buttons(&ShelfState::default()).show);
    }
}
