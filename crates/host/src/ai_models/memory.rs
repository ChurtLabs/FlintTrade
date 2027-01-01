//! What the user lets their AIs remember: short notes in [`FILE`].
//!
//! Only the user adds one, also when its words were an AI's, and only the
//! user takes one off. The AI for trading and the AI that helps read them;
//! no AI can write here, and a note changes no limit.

use std::io::ErrorKind;
use std::path::Path;

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::agent_runs::stamp;
use flinttrade_store::files::save_whole;
use flinttrade_view::helper::{AiMemory, AiNote, LONGEST_NOTE, MOST_NOTES};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Refusal, bad, text};

/// The notes, in the workspace.
pub const FILE: &str = "ai-memory.json";

/// The file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    /// The number of the newest note, never used again.
    last: u64,
    notes: Vec<AiNote>,
}

fn kept(root: &Path) -> Result<Kept, Refusal> {
    let unread = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "FlintTrade couldn't read its notes for your AI. Nothing was changed.".to_owned(),
        )
    };
    match std::fs::read(root.join(FILE)) {
        Ok(text) => serde_json::from_slice(&text).map_err(|_| unread()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Kept::default()),
        Err(_) => Err(unread()),
    }
}

fn keep(root: &Path, kept: &Kept) -> Result<(), Refusal> {
    let unsaved = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "The note could not be saved. Nothing was changed.".to_owned(),
        )
    };
    let text = serde_json::to_vec_pretty(kept).map_err(|_| unsaved())?;
    save_whole(&root.join(FILE), &text).map_err(|_| unsaved())
}

/// Every note, oldest first.
pub(super) fn read(root: &Path) -> Result<AiMemory, Refusal> {
    Ok(AiMemory {
        notes: kept(root)?.notes,
    })
}

/// Adds the note in `body`.
pub(super) fn add(
    root: &Path,
    body: &Map<String, Value>,
    now: IstDateTime,
) -> Result<AiMemory, Refusal> {
    let note = text(body, "text").ok_or_else(|| bad("Write the note first."))?;
    // One line, so that a note can't look like another part of a question.
    let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if note.chars().count() > LONGEST_NOTE {
        return Err(bad(format!(
            "A note can have up to {LONGEST_NOTE} characters."
        )));
    }
    let mut kept = kept(root)?;
    if kept.notes.iter().any(|one| one.text == note) {
        return Ok(AiMemory { notes: kept.notes });
    }
    if kept.notes.len() >= MOST_NOTES {
        return Err((
            StatusCode::CONFLICT,
            format!("FlintTrade keeps up to {MOST_NOTES} notes. Forget one first."),
        ));
    }
    kept.last += 1;
    kept.notes.push(AiNote {
        id: kept.last,
        text: note,
        from_ai: body.get("from_ai").and_then(Value::as_bool) == Some(true),
        added: stamp(now),
    });
    keep(root, &kept)?;
    Ok(AiMemory { notes: kept.notes })
}

/// Forgets the note named in `body`.
pub(super) fn forget(root: &Path, body: &Map<String, Value>) -> Result<AiMemory, Refusal> {
    let id = body.get("id").and_then(Value::as_u64);
    let id = id.ok_or_else(|| bad("Name the note."))?;
    let mut kept = kept(root)?;
    kept.notes.retain(|note| note.id != id);
    keep(root, &kept)?;
    Ok(AiMemory { notes: kept.notes })
}
