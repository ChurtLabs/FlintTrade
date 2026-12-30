//! The hash-chained audit log: one JSON line per event in
//! `audit_<IST day>.jsonl`, shared with Python's `AuditLogger`.
//!
//! Every record holds its number (`seq`), the hash of the record before it
//! (`prev_hash`, 64 zeros for the first) and its own `hash`: the SHA-256 of
//! its canonical JSON without that field. The chain runs on across days and
//! restarts, so a record edited, removed or put in later shows. Both writers
//! take the same `.audit-chain.lock` for every append, and each checks the
//! whole chain first: nothing is ever written behind a break.
//!
//! An append is flushed to the disk before it is answered. Python compresses
//! older days (`.jsonl.gz`); they are read here and never written.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flinttrade_core::ist::IST;
use sha2::{Digest as _, Sha256};
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use crate::lease::{self, LeaseError};
use crate::pyjson::{self, Style, Value};
use crate::workspace::{self, Workspace};

/// The hash before the first record.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const LOCK_FILE: &str = ".audit-chain.lock";
const LOCK_WAIT: Duration = Duration::from_secs(10);
/// The archive folder Python writes into the settings when none is chosen.
const DEFAULT_ARCHIVE: &str = "~/.flinttrade/archive";
/// The names every record carries, which an event's own fields may not use.
const RESERVED: [&str; 5] = ["ts", "event_type", "seq", "prev_hash", "hash"];
/// The id of an event that is recorded once.
const EVENT_ID: &str = "event_id";

/// How a record is hashed: sorted keys, no spaces, UTF-8 as it is.
const CANONICAL: Style = Style {
    ensure_ascii: false,
    sort_keys: true,
    ..Style::COMPACT
};
/// How a record is written.
const LINE: Style = Style {
    ensure_ascii: false,
    ..Style::DEFAULT
};

/// Why nothing was appended.
#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    /// The chain is broken; nothing is written behind a break.
    #[error("the audit chain is broken in {}: {}", .0.file, .0.reason)]
    Broken(ChainBreak),
    /// The only chained record is not the first one and what it follows is
    /// gone, so it cannot be told whether it is the newest.
    #[error("the audit chain's last record is missing the one before it")]
    NoPredecessor,
    /// The log already holds a later day, or today's file was compressed.
    #[error("the audit log already holds {0}; the clock may be wrong")]
    LaterDay(String),
    /// A field uses a name the record keeps for itself, or one twice.
    #[error("the audit event's field {0:?} is not allowed")]
    Field(String),
    /// The chain holds another event under this id, or the same one twice.
    #[error("the audit log already holds something else as event {0}")]
    Repeated(String),
    /// The old audit folder has not been moved into this workspace yet.
    #[error("the audit log in {0} has not been moved into this workspace yet")]
    NotMoved(PathBuf),
    /// The workspace's settings could not be read.
    #[error("the workspace settings could not be read")]
    Settings,
    /// Another writer held the lock too long, or the lock is not usable.
    #[error(transparent)]
    Lock(#[from] LeaseError),
    /// The files could not be read or written.
    #[error("the audit log could not be used: {0}")]
    Io(#[from] io::Error),
}

/// The first place the chain does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainBreak {
    /// The file.
    pub file: String,
    /// The record in it, counted from 0 without blank lines; `None` when
    /// the file could not be read at all.
    pub line: Option<usize>,
    /// What is wrong.
    pub reason: String,
}

/// What a check of the whole chain found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainReport {
    /// The chained records that hold.
    pub checked: u64,
    /// The first chained record is the chain's very first.
    pub anchored_at_genesis: bool,
    /// The first break; `None` when every record holds.
    pub broken: Option<ChainBreak>,
}

struct Tail {
    hash: String,
    /// The number the next record gets.
    next: i64,
}

/// The audit log in one folder.
#[derive(Debug, Clone)]
pub struct AuditChain {
    dir: PathBuf,
}

impl AuditChain {
    /// The audit log in `dir`, made on the first append.
    #[must_use]
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The audit log Python's backend keeps for the workspace at `root`:
    /// `AUDIT_LOG_DIR` when set, or `audit` in the settings' archive folder
    /// (`<workspace>/archive` unless another was chosen).
    ///
    /// # Errors
    ///
    /// When the settings cannot be read, or the workspace still waits for
    /// Python to move the log of an older version into it.
    pub fn for_workspace(root: &Path) -> Result<Self, AuditError> {
        let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        let chosen_root = set("FLINTTRADE_WORKSPACE_DIR") || set("FLINTTRADE_HOME");
        let older = if chosen_root {
            None
        } else {
            workspace::home_dir().map(|home| home.join(".flinttrade").join("archive"))
        };
        Ok(Self::at(folder(
            root,
            std::env::var_os("AUDIT_LOG_DIR"),
            older.as_deref(),
        )?))
    }

    /// The folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Appends one event, stamped now in IST, and answers its hash once it
    /// is on the disk.
    ///
    /// # Errors
    ///
    /// When the chain does not hold, the lock was not free within ten
    /// seconds, or the record could not be written. Nothing is then added,
    /// unless the disk failed after the write.
    pub fn append(
        &self,
        event_type: &str,
        fields: Vec<(String, Value)>,
    ) -> Result<String, AuditError> {
        self.append_with(event_type, fields, OffsetDateTime::now_utc)
    }

    /// The same, with the clock given: it is read once the lock is held, so
    /// records are in the order of their times.
    ///
    /// # Errors
    ///
    /// As [`append`](Self::append).
    pub fn append_with(
        &self,
        event_type: &str,
        fields: Vec<(String, Value)>,
        now: impl FnOnce() -> OffsetDateTime,
    ) -> Result<String, AuditError> {
        self.record(event_type, None, fields, now)
    }

    /// Appends an event that has its own id, unless the chain holds it
    /// already. Answers its hash once it is on the disk, so an append whose
    /// answer was lost can be asked for again.
    ///
    /// # Errors
    ///
    /// As [`append`](Self::append), and [`AuditError::Repeated`] when the
    /// chain holds something else under that id.
    pub fn append_once(
        &self,
        event_type: &str,
        event_id: &str,
        fields: Vec<(String, Value)>,
    ) -> Result<String, AuditError> {
        self.record(event_type, Some(event_id), fields, OffsetDateTime::now_utc)
    }

    fn record(
        &self,
        event_type: &str,
        event_id: Option<&str>,
        fields: Vec<(String, Value)>,
        now: impl FnOnce() -> OffsetDateTime,
    ) -> Result<String, AuditError> {
        let mut entries: Vec<(String, Value)> = Vec::with_capacity(fields.len() + 6);
        if let Some(id) = event_id {
            entries.push((EVENT_ID.to_owned(), Value::Str(id.to_owned())));
        }
        for (name, value) in fields {
            if RESERVED.contains(&name.as_str()) || entries.iter().any(|(had, _)| *had == name) {
                return Err(AuditError::Field(name));
            }
            entries.push((name, value));
        }
        fs::create_dir_all(&self.dir)?;
        let _held = self.lock()?;
        let files = self.files()?;
        if let Some((_, last)) = files.last_key_value()
            && !compressed(last)
        {
            drop_torn_tail(last)?;
        }
        let (report, tail) = check(&files);
        if let Some(broken) = report.broken {
            return Err(AuditError::Broken(broken));
        }
        if report.checked == 1 && !report.anchored_at_genesis {
            return Err(AuditError::NoPredecessor);
        }
        if let Some(id) = event_id
            && let Some((path, held)) = find(&files, id)?
        {
            let hash = held.get("hash").and_then(Value::as_str).unwrap_or("");
            if hash.is_empty() || !is_same_event(&held, event_type, &entries) {
                return Err(AuditError::Repeated(id.to_owned()));
            }
            // Whoever wrote it may have stopped before it was on the disk.
            // Windows flushes only a file that was opened for writing.
            OpenOptions::new().append(true).open(path)?.sync_all()?;
            sync_dir(&self.dir)?;
            return Ok(hash.to_owned());
        }

        let now = now().to_offset(IST);
        let day = now.date();
        if let Some((last, path)) = files.last_key_value()
            && (*last > day || (*last == day && compressed(path)))
        {
            return Err(AuditError::LaterDay(name_of(path)));
        }
        entries.splice(
            0..0,
            [
                ("ts".to_owned(), Value::Str(iso(now))),
                ("event_type".to_owned(), Value::Str(event_type.to_owned())),
            ],
        );
        entries.push(("seq".to_owned(), Value::int(tail.next)));
        entries.push(("prev_hash".to_owned(), Value::Str(tail.hash)));
        let hash = hash_of(&entries);
        entries.push(("hash".to_owned(), Value::Str(hash.clone())));
        let mut line = pyjson::dumps(&Value::Object(entries), LINE);
        line.push('\n');

        let path = self.dir.join(format!("audit_{}.jsonl", day_text(day)));
        let existed = path.exists();
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        file.write_all(line.as_bytes())?;
        file.sync_all()?;
        if !existed {
            sync_dir(&self.dir)?;
        }
        Ok(hash)
    }

    /// Checks every record, oldest first.
    ///
    /// Records from before the chain (with no `hash`) are passed over until
    /// the first chained one. Oldest days removed on purpose cannot be told
    /// from the log alone: `anchored_at_genesis` says whether it starts at
    /// the very first record.
    ///
    /// # Errors
    ///
    /// When the lock or the folder could not be used. A break is an answer,
    /// not an error.
    pub fn verify(&self) -> Result<ChainReport, AuditError> {
        fs::create_dir_all(&self.dir)?;
        let _held = self.lock()?;
        Ok(check(&self.files()?).0)
    }

    /// The records of one IST day, oldest first; none when nothing was
    /// recorded. A last line a crash left half written is passed over, as
    /// the next append cuts it off.
    ///
    /// # Errors
    ///
    /// When the lock or the day's file could not be used, or a line in it
    /// does not read. [`verify`](Self::verify) checks the chain itself.
    pub fn day(&self, day: Date) -> Result<Vec<Value>, AuditError> {
        // Reading makes no folder.
        if !self.dir.is_dir() {
            return Ok(Vec::new());
        }
        let _held = self.lock()?;
        let Some(path) = self.files()?.remove(&day) else {
            return Ok(Vec::new());
        };
        let text = read(&path)?;
        let whole = if compressed(&path) {
            text.as_str()
        } else {
            text.rfind('\n').map_or("", |end| &text[..end])
        };
        whole
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                pyjson::parse_any_float(line)
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid JSON").into())
            })
            .collect()
    }

    fn lock(&self) -> Result<File, AuditError> {
        Ok(lease::lock_within(&self.dir.join(LOCK_FILE), LOCK_WAIT)?)
    }

    /// One file per day. While Python compresses a day both forms can be
    /// there; the plain one counts.
    fn files(&self) -> io::Result<BTreeMap<Date, PathBuf>> {
        let mut days = BTreeMap::new();
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            let name = name_of(&path);
            let Some(rest) = name.strip_prefix("audit_") else {
                continue;
            };
            let (day, plain) = match rest.strip_suffix(".jsonl") {
                Some(day) => (day, true),
                None => match rest.strip_suffix(".jsonl.gz") {
                    Some(day) => (day, false),
                    None => continue,
                },
            };
            let Ok(date) = Date::parse(day, format_description!("[year]-[month]-[day]")) else {
                continue;
            };
            if day_text(date) == day && (plain || !days.contains_key(&date)) {
                days.insert(date, path);
            }
        }
        Ok(days)
    }
}

/// Where the log is. `older` is the archive folder of before the workspace
/// moved, when the workspace is where it is by default.
fn folder(
    root: &Path,
    chosen: Option<OsString>,
    older: Option<&Path>,
) -> Result<PathBuf, AuditError> {
    if let Some(dir) = chosen.filter(|dir| !dir.is_empty()) {
        return Ok(workspace::expand_user(PathBuf::from(dir)));
    }
    let workspace = Workspace::at(root).map_err(|_| AuditError::Settings)?;
    let archive = match fs::read(workspace.join("workspace.json")) {
        Ok(bytes) => {
            let settings: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| AuditError::Settings)?;
            match settings.pointer("/storage/archive") {
                None => None,
                Some(value) => {
                    let text = value.as_str().ok_or(AuditError::Settings)?;
                    (text != DEFAULT_ARCHIVE).then(|| text.to_owned())
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err(AuditError::Settings),
    };
    if let Some(archive) = archive {
        return Ok(workspace::expand_user(PathBuf::from(archive)).join("audit"));
    }
    let dir = workspace.join("archive").join("audit");
    if let Some(older) = older.map(|older| older.join("audit"))
        && older != dir
        && older.is_dir()
        && !dir.exists()
    {
        return Err(AuditError::NotMoved(older));
    }
    Ok(dir)
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn compressed(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "gz")
}

fn day_text(day: Date) -> String {
    day.format(format_description!("[year]-[month]-[day]"))
        .unwrap_or_default()
}

/// Python's `datetime.isoformat()`: microseconds, left out when they are 0.
pub(crate) fn iso(at: OffsetDateTime) -> String {
    let format = if at.microsecond() == 0 {
        format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second][offset_hour sign:mandatory]:[offset_minute]"
        )
    } else {
        format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:6][offset_hour sign:mandatory]:[offset_minute]"
        )
    };
    at.format(format).unwrap_or_default()
}

fn hash_of(entries: &[(String, Value)]) -> String {
    let kept = entries
        .iter()
        .filter(|(name, _)| name != "hash")
        .cloned()
        .collect();
    Sha256::digest(pyjson::dumps(&Value::Object(kept), CANONICAL))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn read(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    let mut file = File::open(path)?;
    if compressed(path) {
        flate2::read::MultiGzDecoder::new(file).read_to_string(&mut text)?;
    } else {
        file.read_to_string(&mut text)?;
    }
    Ok(text)
}

/// Checks the chain through `files` and answers where the next record goes.
fn check(files: &BTreeMap<Date, PathBuf>) -> (ChainReport, Tail) {
    let mut report = ChainReport {
        checked: 0,
        anchored_at_genesis: false,
        broken: None,
    };
    let mut tail: Option<Tail> = None;
    'files: for path in files.values() {
        let broken = |line, reason: String| {
            Some(ChainBreak {
                file: name_of(path),
                line,
                reason,
            })
        };
        let text = match read(path) {
            Ok(text) => text,
            Err(error) => {
                report.broken = broken(None, format!("unreadable: {error}"));
                break;
            }
        };
        for (index, line) in text.lines().filter(|l| !l.trim().is_empty()).enumerate() {
            let Ok(record) = pyjson::parse_any_float(line) else {
                report.broken = broken(Some(index), "invalid JSON".to_owned());
                break 'files;
            };
            let hash = record.get("hash").and_then(Value::as_str).unwrap_or("");
            let seq = record.get("seq").and_then(Value::as_i64);
            let prev = record.get("prev_hash").and_then(Value::as_str);
            if tail.is_none() {
                if matches!(record.get("hash"), None | Some(Value::Null)) || hash.is_empty() {
                    continue;
                }
                report.anchored_at_genesis = prev == Some(GENESIS_HASH) && seq == Some(0);
            }
            let expected = tail.take().unwrap_or_else(|| Tail {
                hash: prev.unwrap_or(GENESIS_HASH).to_owned(),
                next: seq.unwrap_or(0),
            });
            let reason = if hash.is_empty() {
                Some(
                    "chained-region record is missing its hash (deletion or insertion?)".to_owned(),
                )
            } else if prev != Some(expected.hash.as_str()) {
                Some("prev_hash does not link to the previous record's hash".to_owned())
            } else if !matches!(&record, Value::Object(entries) if hash_of(entries) == hash) {
                Some("record content does not match its hash (tampered)".to_owned())
            } else if seq != Some(expected.next) || expected.next < 0 {
                Some(format!("seq gap: expected {}", expected.next))
            } else {
                None
            };
            if let Some(reason) = reason {
                report.broken = broken(Some(index), reason);
                break 'files;
            }
            report.checked += 1;
            tail = Some(Tail {
                hash: hash.to_owned(),
                next: expected.next + 1,
            });
        }
    }
    let tail = tail.unwrap_or_else(|| Tail {
        hash: GENESIS_HASH.to_owned(),
        next: 0,
    });
    (report, tail)
}

/// The record of the event `id` and the file it is in. The chain has been
/// checked, so every line reads.
fn find(files: &BTreeMap<Date, PathBuf>, id: &str) -> Result<Option<(PathBuf, Value)>, AuditError> {
    let mut found = None;
    for path in files.values() {
        for line in read(path)?.lines().filter(|line| line.contains(id)) {
            let Ok(record) = pyjson::parse_any_float(line) else {
                continue;
            };
            if record.get(EVENT_ID).and_then(Value::as_str) == Some(id)
                && found.replace((path.clone(), record)).is_some()
            {
                return Err(AuditError::Repeated(id.to_owned()));
            }
        }
    }
    Ok(found)
}

/// Whether a stored record is this event: its type and its own fields.
fn is_same_event(record: &Value, event_type: &str, fields: &[(String, Value)]) -> bool {
    let Value::Object(entries) = record else {
        return false;
    };
    let kept = entries
        .iter()
        .filter(|(name, _)| !RESERVED.contains(&name.as_str()))
        .cloned()
        .collect();
    record.get("event_type").and_then(Value::as_str) == Some(event_type)
        && pyjson::dumps(&Value::Object(kept), CANONICAL)
            == pyjson::dumps(&Value::Object(fields.to_vec()), CANONICAL)
}

/// Cuts off a last line a crash left half written. A whole record always
/// ends in a newline and was synced after it, so no record is lost.
fn drop_torn_tail(path: &Path) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let size = file.metadata()?.len();
    let mut end = size;
    let mut block = [0_u8; 4096];
    while end > 0 {
        let start = end.saturating_sub(block.len() as u64);
        let part = &mut block[..usize::try_from(end - start).unwrap_or(0)];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(part)?;
        if let Some(at) = part.iter().rposition(|byte| *byte == b'\n') {
            end = start + at as u64 + 1;
            break;
        }
        end = start;
    }
    if end != size {
        file.set_len(end)?;
        file.sync_all()?;
    }
    Ok(())
}

/// A new file's name must reach the disk too, or a power cut could lose the
/// whole file with its first record.
#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_the_one_python_uses() {
        let dir = tempfile::tempdir().expect("dir");
        let root = std::path::absolute(dir.path()).expect("absolute");
        let settings = |text: &str| fs::write(root.join("workspace.json"), text).expect("write");
        let default = root.join("archive").join("audit");
        let found = |older: Option<&Path>| folder(&root, None, older);

        assert_eq!(found(None).expect("no settings"), default);
        settings(r#"{"storage": {"archive": "~/.flinttrade/archive"}}"#);
        assert_eq!(found(None).expect("default"), default);
        settings(r#"{"storage": {"archive": "/srv/archive"}}"#);
        assert_eq!(
            found(None).expect("chosen"),
            Path::new("/srv/archive/audit")
        );
        assert_eq!(
            folder(&root, Some("/srv/log".into()), None).expect("override"),
            Path::new("/srv/log")
        );
        settings("{");
        assert!(matches!(found(None), Err(AuditError::Settings)));

        settings("{}");
        let older = root.join("older");
        assert_eq!(found(Some(&older)).expect("nothing older"), default);
        fs::create_dir_all(older.join("audit")).expect("older");
        assert!(matches!(found(Some(&older)), Err(AuditError::NotMoved(_))));
        fs::create_dir_all(&default).expect("moved");
        assert_eq!(found(Some(&older)).expect("moved"), default);
    }
}
