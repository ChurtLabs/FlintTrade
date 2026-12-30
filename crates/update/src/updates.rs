//! Looking for a version, fetching it, and handing over to the helper.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use flinttrade_store::Workspace;
use reqwest::{Client, StatusCode, Url};
use serde::de::DeserializeOwned;
use sha2::{Digest as _, Sha256};
use time::OffsetDateTime;

use flinttrade_core::repository;

use crate::helper;
use crate::machine::{self, Package, Place};
use crate::proof::{self, ProofError, Source};
use crate::release::{self, Asset, Files, Found, Release};
use crate::state::{self, Installed, Job, Kept, Settings, Stage};

/// The workflow that builds the installers.
const WORKFLOW: &str = ".github/workflows/desk-installers.yml";
/// Where the files on a release page come from.
const DOWNLOADS: &[&str] = &[
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];
const MOST_INSTALLER: u64 = 400 * 1024 * 1024;
pub(crate) const MOST_TEXT: u64 = 4 * 1024 * 1024;
/// How often FlintTrade looks by itself.
pub(crate) const EVERY: time::Duration = time::Duration::hours(24);
/// The argument that makes the engine's program the helper.
pub const HELPER_ARGUMENT: &str = "--finish-update";

/// An update could not be found, fetched or started.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// Built from source: there is no installer to replace.
    #[error("this FlintTrade was built from source, so it cannot update itself")]
    FromSource,
    /// No release has this version's installer and its proof.
    #[error("GitHub has no installer of version {0} for this computer")]
    NoInstaller(String),
    /// There is nothing newer.
    #[error("this is the newest version")]
    Newest,
    /// There is no version to go back to.
    #[error("there is no version to go back to")]
    NoWayBack,
    /// The installer is still to be downloaded.
    #[error("the update has not been downloaded yet")]
    NotReady,
    /// One is going on.
    #[error("another update is going on")]
    Busy,
    /// GitHub could not be reached.
    #[error("GitHub could not be reached: {0}")]
    Network(#[from] reqwest::Error),
    /// GitHub answered with something else.
    #[error("GitHub's answer cannot be used: {0}")]
    Answer(String),
    /// The installer is not proved.
    #[error(transparent)]
    Proof(#[from] ProofError),
    /// A file could not be read or written.
    #[error("{0}")]
    Files(#[from] io::Error),
}

type Result<T> = std::result::Result<T, UpdateError>;

/// The installers that were fetched for the next installation.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Ready {
    to: Kept,
    from: Kept,
}

/// This FlintTrade's updates.
#[derive(Debug, Clone)]
pub struct Updates {
    dir: PathBuf,
    workspace: PathBuf,
    place: Option<Place>,
    version: String,
    data_format: u32,
}

impl Updates {
    /// The updates of the FlintTrade that runs, `version`, on `workspace`,
    /// whose files are of `data_format`.
    #[must_use]
    pub fn new(workspace: &Workspace, version: &str, data_format: u32) -> Self {
        Self {
            dir: workspace.updates_dir(),
            workspace: workspace.root().to_path_buf(),
            place: Place::here(),
            version: version.to_owned(),
            data_format,
        }
    }

    /// The same, installed at `place`. For tests.
    #[doc(hidden)]
    #[must_use]
    pub fn installed_at(mut self, place: Place) -> Self {
        self.place = Some(place);
        self
    }

    /// The folder the installers and the state are in.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether this FlintTrade can update itself.
    #[must_use]
    pub fn can_update(&self) -> bool {
        self.place.is_some()
    }

    /// The user's choices.
    #[must_use]
    pub fn settings(&self) -> Settings {
        state::read(&self.dir, state::SETTINGS).unwrap_or_default()
    }

    /// Change the user's choices.
    ///
    /// # Errors
    ///
    /// When they cannot be written.
    pub fn choose(&self, settings: Settings) -> Result<()> {
        self.make_dir()?;
        Ok(state::write(&self.dir, state::SETTINGS, &settings)?)
    }

    /// The newer version that was last seen.
    #[must_use]
    pub fn found(&self) -> Option<Found> {
        state::read::<Found>(&self.dir, state::FOUND)
            // Without a page it is only the time of a look that found nothing,
            // written by a version that the user has gone back from.
            .filter(|found| !found.page.is_empty())
            .filter(|found| release::is_newer(&found.version, &self.version))
    }

    /// The version that is downloaded and proved.
    #[must_use]
    pub fn ready(&self) -> Option<String> {
        self.ready_files().map(|ready| ready.to.version)
    }

    /// The version the user can go back to.
    #[must_use]
    pub fn before(&self) -> Option<String> {
        self.installed().map(|installed| installed.before.version)
    }

    /// Whether going back needs the workspace's older files, because the
    /// version before cannot read today's. What was added since is then not
    /// in the older version; it is kept aside.
    #[must_use]
    pub fn going_back_needs_older_files(&self) -> bool {
        self.installed()
            .is_some_and(|installed| installed.data_format < self.data_format)
    }

    /// How the last installation ended.
    #[must_use]
    pub fn last(&self) -> Option<state::Result> {
        state::read(&self.dir, state::RESULT)
    }

    /// Whether it is time to look, as the user chose.
    #[must_use]
    pub fn is_due(&self, now: OffsetDateTime) -> bool {
        self.can_update()
            && self.settings().look
            && state::read::<Found>(&self.dir, state::FOUND)
                .is_none_or(|found| now - found.seen >= EVERY || found.seen > now)
    }

    /// Ask GitHub for a later release. `None` when this is the newest.
    ///
    /// # Errors
    ///
    /// When this was built from source, or GitHub cannot be asked.
    pub async fn look(&self) -> Result<Option<Found>> {
        let place = self.place.as_ref().ok_or(UpdateError::FromSource)?;
        self.make_dir()?;
        let files = release::newest(&self.releases().await?, place.package, &self.version);
        // Also written when there is nothing, as the time of the last look.
        let found = Found {
            version: files
                .as_ref()
                .map_or(&self.version, |files| &files.version)
                .clone(),
            page: files
                .as_ref()
                .map(|files| files.page.clone())
                .unwrap_or_default(),
            size: files.as_ref().map_or(0, |files| files.installer.size),
            seen: OffsetDateTime::now_utc(),
        };
        state::write(&self.dir, state::FOUND, &found)?;
        Ok(self.found())
    }

    /// Download and prove the latest version's installer, and this version's
    /// own as the way back. Returns the version that is ready.
    ///
    /// # Errors
    ///
    /// When there is nothing newer, or either installer cannot be had or is
    /// not proved.
    pub async fn prepare(&self) -> Result<String> {
        let place = self.place.as_ref().ok_or(UpdateError::FromSource)?;
        self.make_dir()?;
        let _lock = helper::lock(&self.dir)?.ok_or(UpdateError::Busy)?;
        let files = release::newest(&self.releases().await?, place.package, &self.version)
            .ok_or(UpdateError::Newest)?;
        let from = self.own_installer(place).await?;
        let to = self.fetch(&files).await?;
        let version = to.version.clone();
        state::write(&self.dir, state::READY, &Ready { to, from })?;
        Ok(version)
    }

    /// Start installing the version that is ready. FlintTrade must close
    /// next: the helper waits for that.
    ///
    /// # Errors
    ///
    /// When none is ready or the helper cannot be started.
    pub fn begin(&self) -> Result<()> {
        let ready = self.ready_files().ok_or(UpdateError::NotReady)?;
        self.hand_over(ready.to, ready.from, None)
    }

    /// Start going back to the version before. FlintTrade must close next.
    ///
    /// # Errors
    ///
    /// When there is none or the helper cannot be started.
    pub fn go_back(&self) -> Result<()> {
        let installed = self.installed().ok_or(UpdateError::NoWayBack)?;
        let older = self
            .going_back_needs_older_files()
            .then(|| installed.snapshot.clone());
        self.hand_over(installed.before, installed.current, older)
    }

    fn hand_over(&self, to: Kept, from: Kept, older_files: Option<String>) -> Result<()> {
        let place = self.place.clone().ok_or(UpdateError::FromSource)?;
        {
            let _lock = helper::lock(&self.dir)?.ok_or(UpdateError::Busy)?;
            let job = Job {
                to,
                from,
                data_format: self.data_format,
                older_files,
                package: place.package,
                desk: place.desk,
                workspace: self.workspace.clone(),
                stage: Stage::Waiting,
                snapshot: None,
            };
            state::write(&self.dir, state::JOB, &job)?;
        }
        let started = self.start_helper();
        if started.is_err() {
            state::clear(&self.dir, state::JOB)?;
        }
        started
    }

    fn start_helper(&self) -> Result<()> {
        let program = self
            .dir
            .join(format!("helper{}", std::env::consts::EXE_SUFFIX));
        fs::copy(std::env::current_exe()?, &program)?;
        let mut command = Command::new(&program);
        command
            .arg(HELPER_ARGUMENT)
            .arg(&self.dir)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        machine::own_environment(&mut command);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        // CREATE_NO_WINDOW, and a group of its own.
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0200);
        command.spawn()?;
        Ok(())
    }

    fn installed(&self) -> Option<Installed> {
        state::read::<Installed>(&self.dir, state::INSTALLED)
            .filter(|installed| installed.current.version == self.version)
            .filter(|installed| self.dir.join(&installed.before.file).is_file())
    }

    fn ready_files(&self) -> Option<Ready> {
        state::read::<Ready>(&self.dir, state::READY).filter(|ready| {
            ready.from.version == self.version
                && release::is_newer(&ready.to.version, &self.version)
                && self.dir.join(&ready.to.file).is_file()
                && self.dir.join(&ready.from.file).is_file()
        })
    }

    /// This version's own installer: the AppImage itself, the one kept from
    /// when it was installed, or a fresh download.
    async fn own_installer(&self, place: &Place) -> Result<Kept> {
        let file = release::installer_name(&self.version, place.package);
        let path = self.dir.join(&file);
        if place.package == Package::AppImage {
            fs::copy(&place.desk, &path)?;
            let sha256 = helper::sha256(&path)?;
            return Ok(Kept {
                version: self.version.clone(),
                file,
                sha256,
            });
        }
        if let Some(Installed { current, .. }) = self.installed()
            && helper::sha256(&self.dir.join(&current.file)).is_ok_and(|now| now == current.sha256)
        {
            return Ok(current);
        }
        let missing = || UpdateError::NoInstaller(self.version.clone());
        let own: Option<Release> = self.ask(&format!("/tags/v{}", self.version)).await?;
        let files = own
            .and_then(|release| release.files(place.package))
            .filter(|files| files.version == self.version)
            .ok_or_else(missing)?;
        self.fetch(&files).await
    }

    /// Download one version's installer and prove it. A file that is not
    /// proved is deleted.
    async fn fetch(&self, files: &Files) -> Result<Kept> {
        let proof = self.text(&files.proof).await?;
        let path = self.dir.join(&files.installer.name);
        let partial = self.dir.join(format!("{}.partial", files.installer.name));
        let fetched = self.download(&files.installer, &partial).await;
        let checked = match fetched {
            Ok(sha256) => {
                let keys = proof::trusted_keys(&self.dir.join("keys")).await?;
                let source = Source {
                    // Every proof must name this number.
                    repository: repository::id(),
                    workflow: WORKFLOW,
                    git_ref: &format!("refs/tags/v{}", files.version),
                };
                proof::check(&keys, &proof, &sha256, source)
                    .map(|()| sha256)
                    .map_err(UpdateError::from)
            }
            Err(error) => Err(error),
        };
        match checked {
            Ok(sha256) => {
                fs::rename(&partial, &path)?;
                Ok(Kept {
                    version: files.version.clone(),
                    file: files.installer.name.clone(),
                    sha256,
                })
            }
            Err(error) => {
                let _ = fs::remove_file(&partial);
                Err(error)
            }
        }
    }

    async fn releases(&self) -> Result<Vec<Release>> {
        Ok(self.ask("?per_page=30").await?.unwrap_or_default())
    }

    /// GitHub's answer about the releases, or `None` when there is none.
    async fn ask<T: DeserializeOwned>(&self, which: &str) -> Result<Option<T>> {
        let answer = client(Duration::from_secs(30))?
            // GitHub redirects it after a rename.
            .get(format!(
                "https://api.github.com/repos/{}/releases{which}",
                repository::slug()
            ))
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?;
        if answer.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let mut body = Vec::new();
        read_all(answer.error_for_status()?, MOST_TEXT, |part| {
            body.extend_from_slice(part);
            Ok(())
        })
        .await?;
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|error| UpdateError::Answer(error.to_string()))
    }

    async fn text(&self, asset: &Asset) -> Result<String> {
        let mut body = Vec::new();
        read_all(
            open(asset, Duration::from_secs(60)).await?,
            MOST_TEXT,
            |part| {
                body.extend_from_slice(part);
                Ok(())
            },
        )
        .await?;
        String::from_utf8(body).map_err(|error| UpdateError::Answer(error.to_string()))
    }

    /// Download `asset` to `path`, and return its SHA-256.
    async fn download(&self, asset: &Asset, path: &Path) -> Result<String> {
        if asset.size > MOST_INSTALLER {
            return Err(UpdateError::Answer("the installer is too large".to_owned()));
        }
        let answer = open(asset, Duration::from_secs(60 * 60)).await?;
        let mut file = fs::File::create(path)?;
        let mut hasher = Sha256::new();
        read_all(answer, asset.size, |part| {
            hasher.update(part);
            file.write_all(part)
        })
        .await?;
        file.sync_all()?;
        Ok(helper::hex(hasher))
    }

    fn make_dir(&self) -> io::Result<()> {
        make_dir(&self.dir)
    }
}

/// Make the updates folder, for this user only.
pub(crate) fn make_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

pub(crate) fn client(whole: Duration) -> Result<Client> {
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else if is_github(attempt.url()) {
            attempt.follow()
        } else {
            attempt.error("a redirect away from GitHub")
        }
    });
    Ok(Client::builder()
        .https_only(true)
        .redirect(redirects)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .timeout(whole)
        // GitHub asks for a name. This one says nothing about the user.
        .user_agent("FlintTrade")
        .build()?)
}

fn is_github(url: &Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| host == "api.github.com" || DOWNLOADS.contains(&host))
}

async fn open(asset: &Asset, whole: Duration) -> Result<reqwest::Response> {
    let url = Url::parse(&asset.browser_download_url)
        .ok()
        .filter(is_github)
        .ok_or_else(|| UpdateError::Answer("a file is not on GitHub".to_owned()))?;
    Ok(client(whole)?.get(url).send().await?.error_for_status()?)
}

/// Hands each part of the answer to `take`, up to `most` bytes in all.
pub(crate) async fn read_all(
    mut answer: reqwest::Response,
    most: u64,
    mut take: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<()> {
    let mut seen = 0_u64;
    while let Some(part) = answer.chunk().await? {
        seen += part.len() as u64;
        if seen > most {
            return Err(UpdateError::Answer(
                "a file is larger than GitHub says".to_owned(),
            ));
        }
        take(&part)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_github_is_ever_asked() {
        for (url, wanted) in [
            (
                "https://github.com/example/app/releases/download/v1/x",
                true,
            ),
            ("https://release-assets.githubusercontent.com/x", true),
            ("http://github.com/x", false),
            ("https://github.com.example.org/x", false),
            ("https://raw.githubusercontent.com/x", false),
        ] {
            assert_eq!(is_github(&Url::parse(url).expect("url")), wanted, "{url}");
        }
    }

    #[test]
    fn a_look_that_found_nothing_is_not_an_offer_after_going_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::at(dir.path()).expect("workspace");
        let found = |version: &str, page: &str, running: &str| {
            let updates = Updates::new(&workspace, running, 1);
            updates.make_dir().expect("folder");
            let seen = Found {
                version: version.to_owned(),
                page: page.to_owned(),
                size: 0,
                seen: OffsetDateTime::now_utc(),
            };
            state::write(updates.dir(), state::FOUND, &seen).expect("found");
            updates.found().map(|found| found.version)
        };
        // 0.2.0 looked and was the newest; the user then went back to 0.1.0.
        assert_eq!(found("0.2.0", "", "0.1.0"), None);
        let page = "https://github.com/example/app/releases/tag/v0.2.0";
        assert_eq!(found("0.2.0", page, "0.1.0").as_deref(), Some("0.2.0"));
        assert_eq!(found("0.2.0", page, "0.2.0"), None);
    }
}
