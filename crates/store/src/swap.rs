//! Replacing a workspace's files so that a stop part way loses nothing.
//!
//! [`swap`] moves what each target holds into one folder, then puts the new
//! files in place. Before the first move it writes what it is about to do to
//! the marker that keeps every backend out of the workspace
//! (`<parent>/.<name>.maintenance/pending.json`), and removes the marker once
//! all of it is on the disk. When a step fails, or the computer stops, the
//! whole swap is undone: at once, or by the next [`WorkspaceLease`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::lease::WorkspaceLease;
use crate::snapshot::{
    SnapshotError, copy_private, create_private_dir, create_private_dir_all, io_at, sibling,
    sync_dir, sync_file, sync_tree, unique_name, write_private,
};

/// Marks a pending file as this module's, not the Python backend's.
const OPERATION: &str = "flinttrade-restore";

/// One file to replace, put in place or move away.
#[derive(Debug)]
pub(crate) struct Change {
    /// Where the file is, or will be.
    pub(crate) target: PathBuf,
    /// Its path in the folder that keeps what was replaced.
    pub(crate) aside: String,
    /// The file to copy there; `None` only moves the target away.
    pub(crate) source: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    operation: String,
    aside_dir: PathBuf,
    steps: Vec<Step>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Step {
    target: PathBuf,
    aside: String,
    /// The target held a file before the swap.
    held: bool,
}

/// Make every change, or none. Returns the folder holding what was replaced,
/// if anything was, and the paths in it.
///
/// # Errors
///
/// When a step fails. The changes made so far are undone first; if that
/// fails too, the marker stays and the next lease tries again.
pub(crate) fn swap(
    lease: &WorkspaceLease,
    changes: &[Change],
) -> Result<(Option<PathBuf>, Vec<String>), SnapshotError> {
    let snapshots = lease.workspace().snapshots_dir();
    create_private_dir(&snapshots)?;
    let stamp = OffsetDateTime::now_utc()
        .format(format_description!(
            "[year][month][day]T[hour][minute][second]Z"
        ))
        .unwrap_or_default();
    let aside_dir = snapshots.join(unique_name(&snapshots, &format!(".replaced-{stamp}")));
    let pending = Pending {
        operation: OPERATION.to_owned(),
        aside_dir,
        steps: changes
            .iter()
            .map(|change| Step {
                target: change.target.clone(),
                aside: change.aside.clone(),
                held: change.target.symlink_metadata().is_ok(),
            })
            .collect(),
    };
    let marker = marker(lease.workspace().root());
    if let Some(dir) = marker.parent() {
        create_private_dir(dir)?;
    }
    let draft = sibling(&marker, ".new");
    remove_if_there(&draft)?;
    write_private(&draft, &serde_json::to_vec(&pending).unwrap_or_default())?;
    fs::rename(&draft, &marker).map_err(io_at("cannot publish", &marker))?;
    sync_parent(&marker)?;

    if let Err(error) = apply(&pending, changes) {
        if undo(&pending).is_ok() {
            finish(&marker)?;
        }
        return Err(error);
    }
    finish(&marker)?;
    let replaced: Vec<String> = pending
        .steps
        .into_iter()
        .filter(|step| step.held)
        .map(|step| step.aside)
        .collect();
    Ok((
        (!replaced.is_empty()).then_some(pending.aside_dir),
        replaced,
    ))
}

fn apply(pending: &Pending, changes: &[Change]) -> Result<(), SnapshotError> {
    if pending.steps.iter().any(|step| step.held) {
        create_private_dir_all(&pending.aside_dir)?;
        for step in pending.steps.iter().filter(|step| step.held) {
            let aside = pending.aside_dir.join(&step.aside);
            if let Some(parent) = aside.parent() {
                create_private_dir_all(parent)?;
            }
            move_file(&step.target, &aside)?;
        }
        sync_tree(&pending.aside_dir)?;
    }
    for change in changes {
        let Some(source) = &change.source else {
            continue;
        };
        if let Some(parent) = change.target.parent() {
            create_private_dir_all(parent)?;
        }
        put(source, &change.target)?;
    }
    Ok(())
}

/// Put back what a swap moved and remove what it added. Safe to repeat. One
/// file that cannot be put back does not hold up the others.
fn undo(pending: &Pending) -> Result<(), SnapshotError> {
    let mut failed = None;
    for step in &pending.steps {
        if let Err(error) = undo_step(&pending.aside_dir, step) {
            failed.get_or_insert(error);
        }
    }
    if let Some(error) = failed {
        return Err(error);
    }
    if pending.aside_dir.is_dir() {
        fs::remove_dir_all(&pending.aside_dir)
            .map_err(io_at("cannot clear", &pending.aside_dir))?;
    }
    Ok(())
}

fn undo_step(aside_dir: &Path, step: &Step) -> Result<(), SnapshotError> {
    // A half-written copy does no harm where it is.
    let _ = remove_if_there(&sibling(&step.target, ".restoring"));
    let aside = aside_dir.join(&step.aside);
    if aside.symlink_metadata().is_ok() {
        // Either the target is gone, or it is the new file.
        remove_if_there(&step.target)?;
        if let Some(parent) = step.target.parent() {
            create_private_dir_all(parent)?;
        }
        move_file(&aside, &step.target)
    } else if step.held {
        // Never moved.
        Ok(())
    } else {
        remove_if_there(&step.target)
    }
}

/// Undo a swap the last owner of the workspace never finished. False when
/// the marker is not one of ours, which only its own recovery may clear.
///
/// # Errors
///
/// When the files cannot be put back; the marker then stays.
pub(crate) fn undo_interrupted(root: &Path) -> Result<bool, SnapshotError> {
    let marker = marker(root);
    let body = fs::read(&marker).map_err(io_at("cannot read", &marker))?;
    let Ok(pending) = serde_json::from_slice::<Pending>(&body) else {
        return Ok(false);
    };
    if pending.operation != OPERATION {
        return Ok(false);
    }
    undo(&pending)?;
    finish(&marker)?;
    Ok(true)
}

/// The marker's path for the workspace at `root`.
pub(crate) fn marker(root: &Path) -> PathBuf {
    let mut dir = std::ffi::OsString::from(".");
    dir.push(root.file_name().unwrap_or_default());
    dir.push(".maintenance");
    root.with_file_name(dir).join("pending.json")
}

fn finish(marker: &Path) -> Result<(), SnapshotError> {
    fs::remove_file(marker).map_err(io_at("cannot clear", marker))?;
    sync_parent(marker)
}

fn put(source: &Path, target: &Path) -> Result<(), SnapshotError> {
    let staging = sibling(target, ".restoring");
    remove_if_there(&staging)?;
    copy_private(source, &staging)?;
    sync_file(&staging)?;
    fs::rename(&staging, target).map_err(io_at("cannot restore", target))?;
    sync_parent(target)
}

/// Rename, or copy and remove when the two are on different disks.
fn move_file(from: &Path, to: &Path) -> Result<(), SnapshotError> {
    match fs::rename(from, to) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            put(from, to)?;
            fs::remove_file(from).map_err(io_at("cannot remove", from))?;
            sync_parent(from)
        }
        done => {
            done.map_err(io_at("cannot move aside", from))?;
            sync_parent(from)?;
            sync_parent(to)
        }
    }
}

fn remove_if_there(path: &Path) -> Result<(), SnapshotError> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(io_at("cannot remove", path)(error))
        }
        _ => Ok(()),
    }
}

fn sync_parent(path: &Path) -> Result<(), SnapshotError> {
    path.parent().map_or(Ok(()), sync_dir)
}
