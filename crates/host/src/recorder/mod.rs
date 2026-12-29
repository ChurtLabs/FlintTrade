//! Records the live prices the host receives, so that a day can be replayed
//! and tested on later. A day that is not recorded can't be recovered.
//!
//! Every quote a broker's feed carries is recorded, whatever asked for it (a
//! chart, an option chain, a resting Practice order), and so are the
//! recorder's own instruments ([`Settings::instruments`], the main indices
//! at first), which it keeps subscribed after the last desk has closed. The
//! files are [`flinttrade_recordings`]'s.
//!
//! Recording never holds up a price or an order. The feed hands each quote
//! to a queue of a fixed length and goes on; a thread of the recorder's own
//! writes it, and another packs finished parts. When the queue is full a
//! quote is dropped, counted and marked in the recording as a gap.
//!
//! It stops by itself, and says so, when the disk is nearly full
//! ([`RecorderConfig::reserve_bytes`]), when today alone reaches the size
//! limit, or when a write fails, and goes on when the cause is gone. Older
//! days are removed, oldest first, to stay within the limit.
//!
//! Two accounts can carry the same instrument. The first feed to send it
//! records it until that feed closes or drops it, so no price is kept twice.

mod routes;
mod settings;
mod writer;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{Detail, InstrumentId, Quote};
use flinttrade_recordings::{Event, NseList, Recorded, Recordings, RecordingsError};
use time::Date;

pub use self::routes::RecorderRoutes;
pub use self::settings::{LEAST_LIMIT_BYTES, SETTINGS_FILE, Settings, SettingsError};
use self::writer::{Message, Packer, Writer};
use crate::prices::hub::Clock;

/// Reads the free bytes of the disk that holds a path.
pub type FreeSpace = Arc<dyn Fn(&Path) -> io::Result<u64> + Send + Sync>;
/// Reads the bytes the recordings take.
pub type UsedSpace = Arc<dyn Fn(&Recordings) -> Result<u64, RecordingsError> + Send + Sync>;

/// How the recorder behaves.
#[derive(Clone)]
pub struct RecorderConfig {
    /// Lines that may wait to be written before the next is dropped.
    pub queue: usize,
    /// How often written lines are handed to the operating system: the most
    /// a crash can lose.
    pub flush_every: Duration,
    /// How often the disk and the size limit are looked at.
    pub check_every: Duration,
    /// The size at which a part is finished and packed.
    pub roll_bytes: u64,
    /// The age at which a part is finished and packed.
    pub roll_after: Duration,
    /// The free disk space that recording never takes, so that the journal,
    /// the vault and the orders always have room.
    pub reserve_bytes: u64,
    /// Reads the disk's free space.
    pub free_space: FreeSpace,
    /// Reads the recordings' size.
    pub used_space: UsedSpace,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            queue: 32_768,
            flush_every: Duration::from_secs(1),
            check_every: Duration::from_secs(15),
            roll_bytes: 64 * 1024 * 1024,
            roll_after: Duration::from_secs(3600),
            reserve_bytes: 2 * 1024 * 1024 * 1024,
            free_space: Arc::new(|path| fs4::available_space(path)),
            used_space: Arc::new(Recordings::bytes),
        }
    }
}

impl fmt::Debug for RecorderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecorderConfig").finish_non_exhaustive()
    }
}

/// What stops or harms the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fault {
    /// The disk is nearly full. Recording waits.
    DiskLow,
    /// Today alone takes the whole size limit. Recording waits.
    LimitReached,
    /// A part could not be written. Recording waits and tries again.
    WriteFailed,
    /// A finished part could not be packed. Its text stays and is tried
    /// again.
    PackFailed,
    /// The settings file did not read, so the defaults apply.
    SettingsUnreadable,
}

impl Fault {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::DiskLow => "disk_low",
            Self::LimitReached => "limit_reached",
            Self::WriteFailed => "write_failed",
            Self::PackFailed => "pack_failed",
            Self::SettingsUnreadable => "settings_unreadable",
        }
    }
}

/// Where the recorder stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Whether its threads run.
    pub running: bool,
    /// Whether any feed is connected.
    pub connected: bool,
    /// Quotes offered since the start, less those another account's feed
    /// already gave.
    pub received: u64,
    /// Quotes written.
    pub written: u64,
    /// Quotes waiting to be written.
    pub waiting: u64,
    /// Quotes not recorded: the queue was full, or recording had stopped.
    pub dropped: u64,
    /// What stops or harms it now: `disk_low`, `limit_reached`,
    /// `write_failed`, `pack_failed`, `settings_unreadable`.
    pub faults: Vec<&'static str>,
}

/// What the feeds, the threads and the routes share.
pub(crate) struct Shared {
    settings: Mutex<Settings>,
    enabled: AtomicBool,
    running: AtomicBool,
    stopping: AtomicBool,
    /// The connected feeds, and which feed records each instrument.
    feeds: Mutex<Feeds>,
    /// A line was dropped after the last one queued.
    gap: AtomicBool,
    received: AtomicU64,
    written: AtomicU64,
    dropped: AtomicU64,
    faults: Mutex<BTreeSet<Fault>>,
}

#[derive(Default)]
struct Feeds {
    connected: BTreeSet<u32>,
    owners: HashMap<InstrumentId, u32>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Notes or clears `fault`, and writes a change to the log.
    pub(crate) fn fault(&self, fault: Fault, why: Option<&str>) {
        let mut faults = lock(&self.faults);
        match why {
            Some(why) => {
                if faults.insert(fault) {
                    eprintln!("flinttrade-host: price recorder: {}: {why}", fault.code());
                }
            }
            None => {
                if faults.remove(&fault) {
                    eprintln!("flinttrade-host: price recorder: {} is over", fault.code());
                }
            }
        }
    }

    pub(crate) fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }
}

/// The recorder: its threads, its settings and how it is doing.
pub struct Recorder {
    shared: Arc<Shared>,
    store: Recordings,
    config: RecorderConfig,
    queue: SyncSender<Message>,
    next_feed: AtomicU32,
    settings_path: std::path::PathBuf,
    changing: Mutex<()>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recorder").finish_non_exhaustive()
    }
}

impl Recorder {
    /// Starts recording into `workspace`, with the user's settings, and
    /// packs what an earlier run left.
    ///
    /// # Errors
    ///
    /// When the operating system gives no thread.
    pub fn start(
        workspace: &Path,
        clock: Arc<dyn Clock>,
        config: RecorderConfig,
    ) -> io::Result<Arc<Self>> {
        let settings_path = workspace.join(SETTINGS_FILE);
        let (settings, unreadable) = match Settings::read(&settings_path) {
            Ok(settings) => (settings, None),
            // Recording a day not wanted can be undone; missing one can't.
            Err(why) => (Settings::default(), Some(why)),
        };
        let shared = Arc::new(Shared {
            enabled: AtomicBool::new(settings.enabled),
            settings: Mutex::new(settings),
            running: AtomicBool::new(true),
            stopping: AtomicBool::new(false),
            feeds: Mutex::default(),
            gap: AtomicBool::new(false),
            received: AtomicU64::new(0),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            faults: Mutex::default(),
        });
        if let Some(why) = unreadable {
            shared.fault(Fault::SettingsUnreadable, Some(&why.to_string()));
        }
        let store = Recordings::of_workspace(workspace);
        let (queue, lines) = sync_channel(config.queue);
        let (packer, parts) = Packer::new(store.clone(), Arc::clone(&shared));
        let packing = std::thread::Builder::new()
            .name("recorder-pack".into())
            .spawn(move || packer.run())?;
        let writer = Writer::new(
            store.clone(),
            workspace.to_path_buf(),
            clock,
            config.clone(),
            Arc::clone(&shared),
            parts,
        );
        let writing = std::thread::Builder::new()
            .name("recorder-write".into())
            .spawn(move || writer.run(&lines))?;
        Ok(Arc::new(Self {
            shared,
            store,
            config,
            queue,
            next_feed: AtomicU32::new(1),
            settings_path,
            changing: Mutex::new(()),
            // The writer first: the packer ends once the writer has.
            threads: Mutex::new(vec![writing, packing]),
        }))
    }

    /// A new feed of `broker`, for its hub to hand quotes to.
    #[must_use]
    pub fn feed(&self, broker: &str) -> FeedTap {
        FeedTap {
            feed: self.next_feed.fetch_add(1, Ordering::Relaxed),
            broker: broker.to_owned(),
            shared: Arc::clone(&self.shared),
            queue: self.queue.clone(),
        }
    }

    /// The user's settings.
    #[must_use]
    pub fn settings(&self) -> Settings {
        self.shared.settings()
    }

    /// Saves `settings` and works by them from now on. The feeds follow
    /// when they next look at what is wanted
    /// ([`PriceService::reconcile`](crate::prices::PriceService::reconcile)).
    ///
    /// # Errors
    ///
    /// When the file cannot be written; nothing then changes.
    pub fn set(&self, settings: Settings) -> io::Result<()> {
        // One change at a time, so that the file and the memory agree.
        let _changing = lock(&self.changing);
        settings.write(&self.settings_path)?;
        self.shared
            .enabled
            .store(settings.enabled, Ordering::SeqCst);
        *lock(&self.shared.settings) = settings;
        self.shared.fault(Fault::SettingsUnreadable, None);
        let _ = self.queue.send(Message::SettingsChanged);
        Ok(())
    }

    /// How it is doing.
    #[must_use]
    pub fn report(&self) -> Report {
        let shared = &self.shared;
        // Written and dropped first: each quote was received before.
        let written = shared.written.load(Ordering::SeqCst);
        let dropped = shared.dropped.load(Ordering::SeqCst);
        let received = shared.received.load(Ordering::SeqCst);
        Report {
            running: shared.running.load(Ordering::SeqCst),
            connected: !lock(&shared.feeds).connected.is_empty(),
            received,
            written,
            waiting: received.saturating_sub(written).saturating_sub(dropped),
            dropped,
            faults: lock(&shared.faults).iter().map(|f| f.code()).collect(),
        }
    }

    /// The recordings, to read.
    #[must_use]
    pub const fn store(&self) -> &Recordings {
        &self.store
    }

    /// Keeps the contract file `exchange` had on `day` with that day's
    /// prices, also while recording is off: it names the shares when
    /// FlintTrade next starts with no internet. Not while the disk is full.
    pub fn keep_contracts(&self, day: Date, exchange: &str, packed: &[u8]) {
        if lock(&self.shared.faults).contains(&Fault::DiskLow) {
            return;
        }
        if let Err(error) = self.store.save_contracts(day, exchange, packed) {
            eprintln!("flinttrade-host: contract file not kept: {error}");
        }
    }

    /// Keeps the `list` NSE made on `day`, as [`keep_contracts`](Self::keep_contracts)
    /// keeps a contract file.
    pub fn keep_nse_list(&self, day: Date, list: NseList, file: &[u8]) {
        if lock(&self.shared.faults).contains(&Fault::DiskLow) {
            return;
        }
        if let Err(error) = self.store.save_nse_list(day, list, file) {
            eprintln!("flinttrade-host: NSE list not kept: {error}");
        }
    }

    /// The bytes the recordings take.
    ///
    /// # Errors
    ///
    /// When a folder cannot be read.
    pub fn used_bytes(&self) -> Result<u64, RecordingsError> {
        (self.config.used_space)(&self.store)
    }

    /// Writes what waits, finishes the part and ends the threads. Quotes
    /// that come later are not recorded. It blocks for a moment.
    pub fn stop(&self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        let _ = self.queue.send(Message::Stop);
        for thread in lock(&self.threads).drain(..) {
            let _ = thread.join();
        }
        self.shared.running.store(false, Ordering::SeqCst);
    }
}

/// One feed's way into the recorder. Nothing here waits: a hub calls it
/// while it passes the same quote on to the desks.
pub struct FeedTap {
    feed: u32,
    broker: String,
    shared: Arc<Shared>,
    queue: SyncSender<Message>,
}

impl fmt::Debug for FeedTap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeedTap")
            .field("feed", &self.feed)
            .field("broker", &self.broker)
            .finish_non_exhaustive()
    }
}

impl FeedTap {
    /// What the recorder itself wants subscribed; nothing when it is off.
    #[must_use]
    pub fn wants(&self) -> BTreeMap<InstrumentId, Detail> {
        if self.shared.enabled.load(Ordering::SeqCst) {
            self.shared.settings().instruments
        } else {
            BTreeMap::new()
        }
    }

    /// The feed connected at `at`.
    pub fn connected(&self, at: IstDateTime) {
        if lock(&self.shared.feeds).connected.insert(self.feed) {
            self.offer(at, Event::Connected);
        }
    }

    /// The feed closed or was lost at `at`.
    pub fn closed(&self, at: IstDateTime) {
        let was_connected = {
            let mut feeds = lock(&self.shared.feeds);
            feeds.owners.retain(|_, feed| *feed != self.feed);
            feeds.connected.remove(&self.feed)
        };
        if was_connected {
            self.offer(at, Event::Lost);
        }
    }

    /// The feed no longer carries `instrument`.
    pub fn unsubscribed(&self, at: IstDateTime, instrument: InstrumentId) {
        let owned = {
            let mut feeds = lock(&self.shared.feeds);
            let owned = feeds.owners.get(&instrument) == Some(&self.feed);
            if owned {
                feeds.owners.remove(&instrument);
            }
            owned
        };
        if owned {
            self.offer(at, Event::Unsubscribed(instrument));
        }
    }

    /// `quote` arrived at `at`; `snapshot` when it is the picture sent on
    /// subscribing.
    pub fn quote(&self, at: IstDateTime, quote: &Quote, snapshot: bool) {
        if !self.shared.enabled.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut feeds = lock(&self.shared.feeds);
            match feeds.owners.get(&quote.instrument) {
                Some(owner) if *owner != self.feed => return,
                Some(_) => {}
                None => {
                    feeds.owners.insert(quote.instrument.clone(), self.feed);
                }
            }
        }
        self.shared.received.fetch_add(1, Ordering::SeqCst);
        let quote = quote.clone();
        if !self.offer(at, Event::Quote { quote, snapshot }) {
            self.shared.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Queues a line; `false` when there was no room, which the next line
    /// that fits then says.
    fn offer(&self, at: IstDateTime, event: Event) -> bool {
        let gap = self.shared.gap.swap(false, Ordering::SeqCst);
        let line = Recorded {
            at,
            broker: self.broker.clone(),
            feed: self.feed,
            event,
        };
        match self.queue.try_send(Message::Line {
            gap,
            line: Box::new(line),
        }) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.shared.gap.store(true, Ordering::SeqCst);
                false
            }
        }
    }
}
