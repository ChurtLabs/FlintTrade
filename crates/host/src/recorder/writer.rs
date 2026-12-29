//! The recorder's two threads: one writes the lines, one packs the parts.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Instant;

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::recordings::{Event, PartWriter, Recorded, Recordings, RecordingsError};
use time::Date;

use super::{Fault, RecorderConfig, Shared};
use crate::prices::hub::Clock;

/// What the writer's queue carries.
pub(super) enum Message {
    /// A line to write; `gap` when lines before it were dropped.
    Line { gap: bool, line: Box<Recorded> },
    /// The user changed the settings.
    SettingsChanged,
    /// Finish and end.
    Stop,
}

/// The part being written.
struct Open {
    day: Date,
    since: Instant,
    part: PartWriter,
    /// Quotes in it that the operating system does not have yet.
    unflushed: u64,
}

/// Writes the lines, and keeps the recording within the disk and the limit.
pub(super) struct Writer {
    store: Recordings,
    workspace: PathBuf,
    clock: Arc<dyn Clock>,
    config: RecorderConfig,
    shared: Arc<Shared>,
    packer: Sender<PathBuf>,
    open: Option<Open>,
    /// Why nothing is written now.
    paused: Option<Fault>,
    /// The next line follows a gap. The first line of a run always does.
    gap: bool,
}

impl Writer {
    pub(super) fn new(
        store: Recordings,
        workspace: PathBuf,
        clock: Arc<dyn Clock>,
        config: RecorderConfig,
        shared: Arc<Shared>,
        packer: Sender<PathBuf>,
    ) -> Self {
        Self {
            store,
            workspace,
            clock,
            config,
            shared,
            packer,
            open: None,
            paused: None,
            gap: true,
        }
    }

    pub(super) fn run(mut self, lines: &Receiver<Message>) {
        let mut flushed = Instant::now();
        let mut checked = Instant::now();
        self.check();
        loop {
            let wait = self.config.flush_every.saturating_sub(flushed.elapsed());
            match lines.recv_timeout(wait) {
                Ok(Message::Line { gap, line }) => {
                    self.gap |= gap;
                    self.line(&line);
                }
                Ok(Message::SettingsChanged) => {
                    if !self.shared.enabled.load(Ordering::SeqCst) {
                        self.end_with_gap();
                    }
                    self.check();
                }
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    self.end_with_gap();
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if flushed.elapsed() >= self.config.flush_every {
                self.flush();
                self.roll_if_due();
                flushed = Instant::now();
            }
            if checked.elapsed() >= self.config.check_every {
                self.check();
                checked = Instant::now();
            }
        }
    }

    fn line(&mut self, line: &Recorded) {
        let quote = u64::from(matches!(line.event, Event::Quote { .. }));
        if !self.shared.enabled.load(Ordering::SeqCst) || self.paused.is_some() {
            self.gap = true;
            self.shared.dropped.fetch_add(quote, Ordering::SeqCst);
            return;
        }
        if let Err(error) = self.write(line, quote) {
            self.shared.dropped.fetch_add(quote, Ordering::SeqCst);
            self.write_failed(&error);
        }
    }

    fn write(&mut self, line: &Recorded, quote: u64) -> Result<(), RecordingsError> {
        let day = line.at.date();
        if self.open.as_ref().is_some_and(|open| open.day != day) {
            self.finish()?;
        }
        if self.open.is_none() {
            self.begin(day)?;
        }
        let Some(open) = self.open.as_mut() else {
            return Ok(());
        };
        if self.gap {
            open.part.write(&missed(line.at))?;
            self.gap = false;
        }
        open.part.write(line)?;
        open.unflushed += quote;
        if open.part.bytes() >= self.config.roll_bytes {
            self.finish()?;
        }
        Ok(())
    }

    fn begin(&mut self, day: Date) -> Result<(), RecordingsError> {
        self.open = Some(Open {
            day,
            since: Instant::now(),
            part: self.store.begin(day)?,
            unflushed: 0,
        });
        Ok(())
    }

    fn flush(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        match open.part.flush() {
            Ok(()) => {
                let written = std::mem::take(&mut open.unflushed);
                self.shared.written.fetch_add(written, Ordering::SeqCst);
            }
            Err(error) => self.write_failed(&error),
        }
    }

    fn roll_if_due(&mut self) {
        let today = self.clock.now().date();
        let due = self
            .open
            .as_ref()
            .is_some_and(|open| open.since.elapsed() >= self.config.roll_after || open.day < today);
        if due && let Err(error) = self.finish() {
            self.write_failed(&error);
        }
    }

    /// Finishes the open part and hands it to be packed.
    fn finish(&mut self) -> Result<(), RecordingsError> {
        self.flush();
        // Gone when the flush failed, which was then dealt with.
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        let path = open.part.path().to_path_buf();
        let finished = open.part.finish();
        let _ = self.packer.send(path);
        finished.map(drop)
    }

    /// Ends the recording for now, saying in the file that it did.
    fn end_with_gap(&mut self) {
        let at = self.clock.now();
        if let Some(open) = self.open.as_mut() {
            let _ = open.part.write(&missed(at));
        }
        if let Err(error) = self.finish() {
            self.write_failed(&error);
        }
        self.gap = true;
    }

    fn write_failed(&mut self, error: &RecordingsError) {
        if let Some(open) = self.open.take() {
            self.shared
                .dropped
                .fetch_add(open.unflushed, Ordering::SeqCst);
            let _ = self.packer.send(open.part.path().to_path_buf());
        }
        self.gap = true;
        self.pause(Fault::WriteFailed, &error.to_string());
    }

    fn pause(&mut self, fault: Fault, why: &str) {
        self.paused = Some(fault);
        self.shared.fault(fault, Some(why));
    }

    fn resume(&mut self, fault: Fault) {
        if self.paused == Some(fault) {
            self.paused = None;
        }
        self.shared.fault(fault, None);
    }

    /// Looks at the disk and the size limit, and stops or goes on.
    fn check(&mut self) {
        self.check_disk();
        self.check_limit();
        if self.paused == Some(Fault::WriteFailed) {
            // Only a part that opens and takes a line's worth clears it.
            match self.begin(self.clock.now().date()) {
                Ok(()) => self.resume(Fault::WriteFailed),
                Err(error) => self.write_failed(&error),
            }
        }
    }

    fn check_disk(&mut self) {
        // The recordings' folder may be a link to another disk.
        let folder = if self.store.root().exists() {
            self.store.root()
        } else {
            &self.workspace
        };
        // Where the free space can't be read, a failed write still stops it.
        let Ok(free) = (self.config.free_space)(folder) else {
            return;
        };
        let reserve = self.config.reserve_bytes;
        let low = self.paused == Some(Fault::DiskLow);
        if low && free >= reserve.saturating_add(reserve / 4) {
            self.resume(Fault::DiskLow);
        } else if !low && self.paused.is_none() && free < reserve {
            self.end_with_gap();
            self.pause(
                Fault::DiskLow,
                &format!("{free} bytes free, {reserve} kept for orders and the journal"),
            );
        }
    }

    fn check_limit(&mut self) {
        let limit = self.shared.settings().limit_bytes;
        let today = self.clock.now().date();
        let used = || (self.config.used_space)(&self.store);
        let over = match used() {
            Ok(bytes) if bytes > limit => match self.store.trim(limit, today) {
                Ok(_) => used().is_ok_and(|bytes| bytes > limit),
                Err(error) => {
                    eprintln!("flinttrade-host: price recorder: {error}");
                    true
                }
            },
            Ok(_) => false,
            Err(_) => return,
        };
        if !over {
            self.resume(Fault::LimitReached);
        } else if self.paused.is_none() {
            self.end_with_gap();
            self.pause(
                Fault::LimitReached,
                "today's recording takes the whole size limit",
            );
        }
    }
}

fn missed(at: IstDateTime) -> Recorded {
    Recorded {
        at,
        broker: String::new(),
        feed: 0,
        event: Event::Missed,
    }
}

/// Packs finished parts, one at a time, beside the writer.
pub(super) struct Packer {
    store: Recordings,
    shared: Arc<Shared>,
    parts: Receiver<PathBuf>,
}

impl Packer {
    pub(super) fn new(store: Recordings, shared: Arc<Shared>) -> (Self, Sender<PathBuf>) {
        let (sender, parts) = channel();
        // Read before the writer opens a part of its own.
        for left in store.unpacked().unwrap_or_default() {
            let _ = sender.send(left);
        }
        let packer = Self {
            store,
            shared,
            parts,
        };
        (packer, sender)
    }

    /// Packs until the writer is gone. On a stop, what is left waits for
    /// the next start.
    pub(super) fn run(self) {
        let mut failed: Vec<PathBuf> = Vec::new();
        while let Ok(part) = self.parts.recv() {
            let mut waiting = std::mem::take(&mut failed);
            waiting.push(part);
            for part in waiting {
                if self.shared.stopping.load(Ordering::SeqCst) {
                    return;
                }
                if let Err(error) = self.pack(&part) {
                    self.shared
                        .fault(Fault::PackFailed, Some(&error.to_string()));
                    failed.push(part);
                }
            }
            if failed.is_empty() {
                self.shared.fault(Fault::PackFailed, None);
            }
        }
    }

    fn pack(&self, part: &Path) -> Result<(), RecordingsError> {
        // Removed meanwhile, with its day, to stay within the limit.
        if !part.exists() {
            return Ok(());
        }
        let packed = self.store.pack(part)?;
        if let Some(packed) = packed.filter(|packed| packed.skipped > 0) {
            eprintln!(
                "flinttrade-host: price recorder: {} unreadable lines left out of {}",
                packed.skipped,
                packed.path.display()
            );
        }
        Ok(())
    }
}
