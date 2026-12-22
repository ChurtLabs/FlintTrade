//! The adopted signal model the chart and the option chain score with.
//!
//! The engine keeps the signal model it trades with in the workspace's
//! models folder, with a Perpetual copy and a manifest beside it
//! ([`flinttrade_desk_core::signals`]). This entity reads that copy when
//! the desk starts, and looks at the manifest again every
//! [`POLL`]: when the manifest's digest changed (a new model was adopted, or
//! a retraining replaced it), or the last read was refused, it reads and
//! checks the model again, off the main thread. The charts and chains
//! observe it and score with whatever it holds now, so a call is always
//! the adopted model's. It reads files only: it talks to no engine route
//! and never reaches the order gate.

use std::path::Path;
use std::time::Duration;

use flinttrade_desk_core::signals::{Adopted, ModelFiles, manifest_digest, read_adopted};
use gpui_kit::*;

/// How often the manifest is looked at again.
pub const POLL: Duration = Duration::from_secs(30);

/// The adopted signal model, as last read.
pub struct SignalDesk {
    adopted: Adopted,
    _poll: Option<Task<()>>,
}

impl SignalDesk {
    /// Reads the adopted model in `workspace`'s models folder, and keeps
    /// looking; with no workspace (a bench run) there is none.
    pub fn new(workspace: Option<&Path>, cx: &mut Context<'_, Self>) -> Self {
        let poll = workspace.map(|w| {
            let files = ModelFiles::in_workspace(w);
            cx.spawn(async move |this, cx| {
                // The manifest digest the held model was read for, and
                // whether that read was refused.
                let mut held: Option<Option<String>> = None;
                let mut refused = false;
                loop {
                    let f = files.clone();
                    let digest = cx
                        .background_executor()
                        .spawn(async move { manifest_digest(&f) })
                        .await;
                    if refused || held.as_ref() != Some(&digest) {
                        let f = files.clone();
                        let adopted = cx
                            .background_executor()
                            .spawn(async move { read_adopted(&f) })
                            .await;
                        refused = matches!(adopted, Adopted::Refused(_));
                        if let Adopted::Refused(why) = &adopted {
                            log::warn!("the adopted signal model was refused: {why}");
                        }
                        held = Some(digest);
                        if this.update(cx, |this, cx| this.set(adopted, cx)).is_err() {
                            return;
                        }
                    }
                    cx.background_executor().timer(POLL).await;
                }
            })
        });
        Self {
            adopted: Adopted::Missing,
            _poll: poll,
        }
    }

    /// The adopted model as last read.
    #[must_use]
    pub const fn adopted(&self) -> &Adopted {
        &self.adopted
    }

    /// Holds `adopted`, and tells whoever observes this.
    pub fn set(&mut self, adopted: Adopted, cx: &mut Context<'_, Self>) {
        self.adopted = adopted;
        cx.notify();
    }
}
