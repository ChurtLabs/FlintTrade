//! The optional download that a script's test needs.

use std::io::{self, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_script::{Download, InstallError, Python};
use flinttrade_store::workspace::PYTHON_BOX_DIR;
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::task::AbortHandle;

/// How long the server may be silent.
const SILENCE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Fetching {
    /// Of the download under way.
    task: Option<AbortHandle>,
    /// Why the last one failed.
    failed: Option<&'static str>,
}

/// Python for scripts: there, not there, or on its way.
pub struct PythonBox {
    python: Python,
    downloads: [Download; 2],
    http: reqwest::Client,
    arrived: Arc<AtomicU64>,
    fetching: Arc<Mutex<Fetching>>,
}

fn lock(fetching: &Mutex<Fetching>) -> MutexGuard<'_, Fetching> {
    fetching.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PythonBox {
    pub fn new(workspace: &Path, downloads: [Download; 2]) -> anyhow::Result<Self> {
        Ok(Self {
            python: Python::new(&workspace.join(PYTHON_BOX_DIR), downloads),
            downloads,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(SILENCE)
                .read_timeout(SILENCE)
                .build()?,
            arrived: Arc::default(),
            fetching: Arc::default(),
        })
    }

    pub const fn python(&self) -> &Python {
        &self.python
    }

    pub fn is_installed(&self) -> bool {
        self.python.is_installed()
    }

    pub fn shown(&self) -> Value {
        let fetching = lock(&self.fetching);
        let mut shown = json!({"bytes": self.downloads.iter().map(|one| one.bytes).sum::<u64>()});
        shown["state"] = json!(if self.is_installed() {
            "installed"
        } else if fetching.task.is_some() {
            shown["done"] = json!(self.arrived.load(Ordering::Relaxed));
            "downloading"
        } else {
            if let Some(code) = fetching.failed {
                shown["error"] = json!(code);
            }
            "absent"
        });
        shown
    }

    /// Starts the download, unless it is there or on its way.
    pub fn fetch(&self, runtime: &Handle) {
        let mut fetching = lock(&self.fetching);
        if self.is_installed() || fetching.task.is_some() {
            return;
        }
        self.arrived.store(0, Ordering::Relaxed);
        fetching.failed = None;
        let (http, python, downloads) = (self.http.clone(), self.python.clone(), self.downloads);
        let arrived = Arc::clone(&self.arrived);
        let shared = Arc::clone(&self.fetching);
        let task = runtime.spawn(async move {
            let got = get(&http, &python, downloads, &arrived).await;
            let mut fetching = lock(&shared);
            fetching.task = None;
            fetching.failed = got.err();
        });
        // The task can't end before this: it needs the lock held here.
        fetching.task = Some(task.abort_handle());
    }

    /// Stops a download and deletes what is there.
    pub fn remove(&self) -> io::Result<()> {
        let mut fetching = lock(&self.fetching);
        if let Some(task) = fetching.task.take() {
            task.abort();
        }
        fetching.failed = None;
        self.python.remove()
    }
}

async fn get(
    http: &reqwest::Client,
    python: &Python,
    [program, indicators]: [Download; 2],
    arrived: &AtomicU64,
) -> Result<(), &'static str> {
    // The small one first, so that a fault shows at once.
    let indicators = get_one(http, indicators, arrived).await?;
    let program = get_one(http, program, arrived).await?;
    let python = python.clone();
    tokio::task::spawn_blocking(move || python.install([program.path(), indicators.path()]))
        .await
        .map_err(|_| "python_not_saved")?
        .map_err(|error| match error {
            InstallError::Different => "python_different",
            InstallError::Save(error) => not_saved(error),
            InstallError::Unpack(_) => "python_not_saved",
        })
}

async fn get_one(
    http: &reqwest::Client,
    download: Download,
    arrived: &AtomicU64,
) -> Result<tempfile::NamedTempFile, &'static str> {
    let mut left = download.bytes;
    let unavailable = |_| "python_unavailable";
    let mut file = tempfile::NamedTempFile::new().map_err(not_saved)?;
    let mut response = http
        .get(download.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(unavailable)?;
    while let Some(part) = response.chunk().await.map_err(unavailable)? {
        let length = u64::try_from(part.len()).unwrap_or(u64::MAX);
        arrived.fetch_add(length, Ordering::Relaxed);
        left = left.checked_sub(length).ok_or("python_different")?;
        file.write_all(&part).map_err(not_saved)?;
    }
    Ok(file)
}

fn not_saved(error: io::Error) -> &'static str {
    eprintln!("flinttrade-host: Python for scripts not saved: {error}");
    "python_not_saved"
}
