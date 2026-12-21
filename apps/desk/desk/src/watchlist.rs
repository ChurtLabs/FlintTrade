//! The watchlists as a GPUI model, saved on every change. The watchlists,
//! scans and their file are plain data in the desk's core
//! ([`flinttrade_desk_core::watchlist`]), re-exported here.

use std::path::{Path, PathBuf};

use gpui_kit::*;

use crate::logbook;
use crate::settings::write_json;

pub use flinttrade_desk_core::watchlist::*;

/// The watchlists, as a GPUI model every watchlists and heatmap widget
/// observes. Every change is written to the file at once.
pub struct WatchStore {
    /// The watchlists and scans.
    pub lists: Watchlists,
    path: PathBuf,
}

impl WatchStore {
    /// The store for the layout file `layout`, read from its watchlists
    /// file.
    #[must_use]
    pub fn new(layout: &Path) -> Self {
        Self {
            lists: read_watchlists(layout),
            path: watch_path(layout),
        }
    }

    /// Applies `change`; when it says something changed, saves the file and
    /// tells every widget watching.
    pub fn change<R>(
        &mut self,
        change: impl FnOnce(&mut Watchlists) -> R,
        changed: impl Fn(&R) -> bool,
        cx: &mut Context<'_, Self>,
    ) -> R {
        let result = change(&mut self.lists);
        if changed(&result) {
            if let Err(e) = write_json(&self.path, &self.lists) {
                logbook::note(&format!(
                    "watchlists: could not save {}: {e}",
                    self.path.display()
                ));
            }
            cx.notify();
        }
        result
    }
}
