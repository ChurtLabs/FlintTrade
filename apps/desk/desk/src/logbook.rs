//! The desk's log: one line per thing worth knowing later, on the terminal
//! and in a file in the platform's log folder.
//!
//! The file is `desk.log` in `FlintTrade` under the platform's log or state
//! folder (see [`log_dir`]). Before a line would take it past [`MAX_BYTES`]
//! it is renamed to `desk.log.1`, replacing the older one, and a new file is
//! started, so the desk never keeps more than about twice that.
//!
//! What goes in: which files the desk read and wrote, where the PIN lock
//! comes from (the database's path, never the PIN or its hash), the
//! graphics adapter, the tray, and (in the file only) GPUI's own warnings
//! and errors. Nothing
//! the person types is ever written, and the lock screen's digits never
//! reach this module.

use std::{
    fs::{File, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use flinttrade_view::en_in;

use crate::top_bar;

/// The log file's name.
pub const LOG_FILE: &str = "desk.log";

/// The size a log file is kept under before it is rotated.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// The platform's log folder for FlintTrade:
///
/// - macOS: `~/Library/Logs/FlintTrade`
/// - Windows: `%LOCALAPPDATA%\FlintTrade\logs`
/// - Linux: `$XDG_STATE_HOME/FlintTrade/logs`, or `~/.local/state/FlintTrade/logs`
#[must_use]
pub fn log_dir() -> PathBuf {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(target_os = "macos") {
        env("HOME")
            .map(|h| h.join("Library/Logs/FlintTrade"))
            .unwrap_or_else(|| std::env::temp_dir().join("FlintTrade"))
    } else if cfg!(target_os = "windows") {
        env("LOCALAPPDATA")
            .or_else(|| env("APPDATA"))
            .unwrap_or_else(std::env::temp_dir)
            .join("FlintTrade")
            .join("logs")
    } else {
        env("XDG_STATE_HOME")
            .or_else(|| env("HOME").map(|h| h.join(".local/state")))
            .unwrap_or_else(std::env::temp_dir)
            .join("FlintTrade")
            .join("logs")
    }
}

/// The default log file.
#[must_use]
pub fn default_log_path() -> PathBuf {
    log_dir().join(LOG_FILE)
}

/// The rotated file beside `path`: `desk.log.1`.
#[must_use]
pub fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

/// An append-only log file that rotates by size.
#[derive(Debug)]
pub struct LogFile {
    path: PathBuf,
    file: File,
    size: u64,
    max: u64,
}

impl LogFile {
    /// Opens `path` for appending, creating it and its folder if needed.
    ///
    /// # Errors
    ///
    /// The error from creating the folder or opening the file.
    pub fn open(path: &Path, max: u64) -> io::Result<Self> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let size = file.metadata()?.len();
        Ok(Self {
            path: path.to_path_buf(),
            file,
            size,
            max: max.max(1),
        })
    }

    /// Where the file is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one line, as written, rotating first if it would take the
    /// file past its size.
    ///
    /// # Errors
    ///
    /// The error from rotating or writing.
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let bytes = u64::try_from(line.len())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        if self.size > 0 && self.size.saturating_add(bytes) > self.max {
            self.rotate()?;
        }
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.file.flush()?;
        self.size = self.size.saturating_add(bytes);
        Ok(())
    }

    /// Renames the file to `desk.log.1`, replacing the older one, and
    /// starts a new file.
    fn rotate(&mut self) -> io::Result<()> {
        let old = rotated_path(&self.path);
        // Windows cannot rename over an existing file.
        match std::fs::remove_file(&old) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        std::fs::rename(&self.path, &old)?;
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.size = 0;
        Ok(())
    }
}

/// The log file, once [`init`] has opened it; `None` inside when it could
/// not be opened.
static LOG: OnceLock<Mutex<Option<LogFile>>> = OnceLock::new();

/// Opens the log file at `path` for the rest of the run and routes GPUI's
/// warnings and errors to it. Returns the path, or the error when the file
/// cannot be opened, in which case lines go to the terminal only.
///
/// # Errors
///
/// The error from opening the file.
pub fn init(path: &Path) -> io::Result<PathBuf> {
    let opened = LogFile::open(path, MAX_BYTES);
    let result = opened
        .as_ref()
        .map(|f| f.path().to_path_buf())
        .map_err(|e| io::Error::new(e.kind(), e.to_string()));
    let _ = LOG.set(Mutex::new(opened.ok()));
    if log::set_logger(&GPUI_LOG).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    result
}

/// Where the log file is, if it is open.
#[must_use]
pub fn path() -> Option<PathBuf> {
    let log = LOG.get()?.lock().ok()?;
    log.as_ref().map(|f| f.path().to_path_buf())
}

/// A log line with its IST time: `15 Dec 2026 09:15:07 IST  layout: ...`.
#[must_use]
pub fn stamped(line: &str) -> String {
    let now = top_bar::now();
    format!("{} {}  {line}", en_in::date(now.date()), en_in::clock(now))
}

/// Writes `line` to the terminal and, when it is open, the log file.
pub fn note(line: &str) {
    eprintln!("{line}");
    to_file(line);
}

/// Writes `line` to the log file only, when it is open.
fn to_file(line: &str) {
    let Some(log) = LOG.get() else {
        return;
    };
    let Ok(mut log) = log.lock() else {
        return;
    };
    if let Some(file) = log.as_mut()
        && let Err(e) = file.write_line(&stamped(line))
    {
        eprintln!("log: could not write {}: {e}", file.path().display());
    }
}

/// GPUI's own warnings and errors, into the log file (not the terminal,
/// which shows only the desk's own lines).
struct GpuiLog;

static GPUI_LOG: GpuiLog = GpuiLog;

impl log::Log for GpuiLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            to_file(&format!(
                "{} {}: {}",
                record.level().as_str().to_lowercase(),
                record.target(),
                record.args()
            ));
        }
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("flinttrade-desk-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[::core::prelude::v1::test]
    fn lines_are_appended_and_the_folder_is_made() {
        let dir = scratch("append");
        let path = dir.join("nested").join(LOG_FILE);
        let mut log = LogFile::open(&path, MAX_BYTES).expect("open");
        log.write_line("one").expect("write");
        log.write_line("two").expect("write");
        drop(log);
        // Opening again appends.
        let mut log = LogFile::open(&path, MAX_BYTES).expect("open");
        log.write_line("three").expect("write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "one\ntwo\nthree\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn the_file_rotates_before_it_passes_its_size() {
        let dir = scratch("rotate");
        let path = dir.join(LOG_FILE);
        // Room for two ten-byte lines (nine characters and a newline).
        let mut log = LogFile::open(&path, 20).expect("open");
        log.write_line("123456789").expect("write");
        log.write_line("abcdefghi").expect("write");
        assert!(!rotated_path(&path).exists());
        log.write_line("ABCDEFGHI").expect("write");
        assert_eq!(
            std::fs::read_to_string(rotated_path(&path)).expect("read"),
            "123456789\nabcdefghi\n"
        );
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "ABCDEFGHI\n");
        // A second rotation replaces the older file, so at most two are kept.
        log.write_line("jklmnopqr").expect("write");
        log.write_line("stuvwxyz0").expect("write");
        assert_eq!(
            std::fs::read_to_string(rotated_path(&path)).expect("read"),
            "ABCDEFGHI\njklmnopqr\n"
        );
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "stuvwxyz0\n");
        // A line longer than the whole limit still goes in, alone.
        let long = "x".repeat(50);
        log.write_line(&long).expect("write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            format!("{long}\n")
        );
        let entries = std::fs::read_dir(&dir).expect("dir").count();
        assert_eq!(entries, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn a_reopened_file_counts_what_is_already_there() {
        let dir = scratch("reopen");
        let path = dir.join(LOG_FILE);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(&path, "0123456789012345678\n").expect("write");
        let mut log = LogFile::open(&path, 25).expect("open");
        log.write_line("next line").expect("write");
        assert!(rotated_path(&path).exists());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "next line\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn lines_carry_the_ist_time() {
        let line = stamped("layout: restored");
        assert!(line.ends_with(" IST  layout: restored"), "{line}");
    }

    #[::core::prelude::v1::test]
    fn the_log_lives_in_a_flinttrade_folder() {
        let path = default_log_path();
        assert!(path.ends_with(LOG_FILE));
        assert!(
            path.components()
                .any(|c| c.as_os_str() == std::ffi::OsStr::new("FlintTrade")),
            "{}",
            path.display()
        );
        assert_eq!(
            rotated_path(Path::new("/a/desk.log")),
            PathBuf::from("/a/desk.log.1")
        );
    }
}
