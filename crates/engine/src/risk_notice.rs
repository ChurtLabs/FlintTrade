//! Whether the user accepted the risk notice as it reads now.
//!
//! [`flinttrade_core::risk_notice`] has the words. What was accepted is kept
//! in the workspace with the notice's date, so changed words are shown again.
//! With it goes whether the user says they signed the undertaking the
//! exchange asks of a client who trades through an API: FlintTrade asks, and
//! judges nothing from the answer. A file that can't be read is an acceptance
//! that isn't there.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;

use flinttrade_core::risk_notice::DATE;
use serde_json::{Value, json};

/// The file, in the workspace.
const FILE: &str = "risk-notice.json";

/// Whether the notice of [`DATE`] was accepted in the workspace at `root`.
#[must_use]
pub fn accepted(root: &Path) -> bool {
    fs::read(root.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_slice::<Value>(&text).ok())
        .is_some_and(|kept| kept["date"] == DATE)
}

/// Keeps that it was accepted at `now`, in Unix seconds. `signed` is the
/// user's word on the undertaking.
pub(crate) fn accept(root: &Path, now: f64, signed: bool) -> io::Result<()> {
    let kept = json!({"date": DATE, "accepted_at": now, "undertaking_signed": signed});
    let path = root.join(FILE);
    let new = path.with_extension("json.partial");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(&serde_json::to_vec_pretty(&kept)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&new, &path)
}
