//! The Studio window's view model: Unsloth Studio as the desk installs it,
//! runs it and signs in to it, in words.
//!
//! The desk's runner fills a [`StudioStatus`] from its own state (whether
//! Studio is installed, which install step runs, where its watchdog stands
//! and whether its keys are held) and [`engine_lines`] words it for the
//! Engine tab. This crate does not depend on the Studio crate, so the runner
//! maps its own types onto the plain ones here.
//!
//! Read only. Nothing here starts, stops or signs in to anything, and no key
//! is ever part of the status.

use crate::system::{Line, Tone};
use crate::words::studio as w;

/// What the install includes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// Chat and model loading.
    #[default]
    Chat,
    /// Chat, model loading and training.
    Training,
}

impl Profile {
    /// The words for it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Chat => w::PROFILE_CHAT,
            Self::Training => w::PROFILE_TRAINING,
        }
    }
}

/// An install step, as it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Downloading the source.
    Fetch,
    /// Choosing the pinned version.
    CheckOut,
    /// Checking the version.
    Verify,
    /// Running Unsloth's installer.
    Install,
    /// Installing unsloth-zoo at the pinned version (Windows).
    PinZoo,
    /// Checking that Studio's Python is the lock's.
    CheckPython,
    /// Reinstalling every package from FlintTrade's lock, hashes checked.
    HashInstall,
    /// Comparing the installed packages with the lock.
    CheckLock,
}

impl Step {
    /// The words for it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fetch => w::STEP_FETCH,
            Self::CheckOut => w::STEP_CHECK_OUT,
            Self::Verify => w::STEP_VERIFY,
            Self::Install => w::STEP_INSTALL,
            Self::PinZoo => w::STEP_PIN_ZOO,
            Self::CheckPython => w::STEP_CHECK_PYTHON,
            Self::HashInstall => w::STEP_HASH_INSTALL,
            Self::CheckLock => w::STEP_CHECK_LOCK,
        }
    }
}

/// Why an install stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallFault {
    /// Windows on a processor other than x86-64, which has no pinned plan.
    WindowsNotX86_64,
    /// The workspace folder is not a full path.
    Folder,
    /// A program the install needs could not start.
    CouldNotStart(Step),
    /// A step failed.
    StepFailed(Step),
    /// The checkout is another version.
    WrongCommit,
    /// Studio's Python is another version than the lock's.
    WrongPython,
    /// The installed packages are not the ones in FlintTrade's lock.
    LockMismatch,
}

/// Whether the install is checked against FlintTrade's hashed lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Packages {
    /// Every PyPI package is reinstalled from the lock with its hashes and
    /// compared with it.
    #[default]
    HashChecked,
    /// The training profile has no lock yet.
    TrainingNotLocked,
    /// This computer has no lock yet.
    PlatformNotLocked,
}

/// Whether Studio is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Installed {
    /// There is no workspace folder to install into.
    NoWorkspace,
    /// Not installed.
    #[default]
    No,
    /// Installed.
    Yes,
    /// Installing, at this step.
    Installing(Step),
    /// The last install stopped.
    Failed(InstallFault),
}

/// Where Studio's process stands, as the watchdog sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Engine {
    /// Not running.
    #[default]
    Off,
    /// Starting its process.
    Launching,
    /// Waiting for its first answer.
    Starting,
    /// Answering, with this many checks missed in a row.
    Running {
        /// Checks missed in a row.
        misses: u32,
    },
    /// Waiting to start again.
    Restarting,
    /// Stopped after restarting too often.
    GaveUp,
    /// Another program answers on Studio's address.
    PortTaken,
}

impl Engine {
    /// Whether Studio answers now, so its screens can be opened.
    #[must_use]
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

/// Why the desk could not sign in to Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFault {
    /// The secret file could not be made or read.
    NoSecret,
    /// The secret file is not in the shape Studio writes.
    BadSecret,
    /// Studio did not accept the secret.
    Refused,
    /// Studio is slowing sign-ins down.
    TooMany,
    /// Studio stopped answering.
    Unreachable,
    /// An answer the desk cannot read.
    Unreadable,
    /// Studio did not make a key.
    MintRefused,
}

impl KeyFault {
    /// The words for it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NoSecret => w::KEY_NO_SECRET,
            Self::BadSecret => w::KEY_BAD_SECRET,
            Self::Refused => w::KEY_REFUSED,
            Self::TooMany => w::KEY_TOO_MANY,
            Self::Unreachable => w::KEY_UNREACHABLE,
            Self::Unreadable => w::KEY_UNREADABLE,
            Self::MintRefused => w::KEY_MINT_REFUSED,
        }
    }
}

/// The desk's keys to Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Keys {
    /// None held.
    #[default]
    None,
    /// Signing in.
    Minting,
    /// Both keys held.
    Ready,
    /// Studio has several accounts, so the desk did not sign in.
    AccountsInUse,
    /// The sign-in failed.
    Failed(KeyFault),
}

/// Everything the Engine tab shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StudioStatus {
    /// Whether Studio is installed.
    pub installed: Installed,
    /// What the install includes.
    pub profile: Profile,
    /// Whether the install is checked against FlintTrade's lock.
    pub packages: Packages,
    /// The pinned release, `2026.10.2`.
    pub version: String,
    /// The pinned commit, in full.
    pub commit: String,
    /// Where its process stands.
    pub engine: Engine,
    /// Restarts in the watchdog's window.
    pub restarts: u32,
    /// Its address, `http://127.0.0.1:5120`.
    pub address: String,
    /// The keys.
    pub keys: Keys,
    /// Studio's folder, when there is a workspace.
    pub home: Option<String>,
    /// The install log, when there is a workspace.
    pub install_log: Option<String>,
    /// Studio's own log, when there is a workspace.
    pub studio_log: Option<String>,
}

fn line(label: &'static str, value: impl Into<String>, tone: Tone) -> Line {
    Line {
        label,
        value: value.into(),
        detail: None,
        tone,
    }
}

fn with_detail(mut l: Line, detail: &str) -> Line {
    l.detail = Some(detail.to_owned());
    l
}

fn installed_line(installed: Installed) -> Line {
    match installed {
        Installed::NoWorkspace => with_detail(
            line(w::INSTALLED, w::NO_WORKSPACE, Tone::Warn),
            w::NO_WORKSPACE_DETAIL,
        ),
        Installed::No => line(w::INSTALLED, w::NOT_INSTALLED, Tone::Plain),
        Installed::Yes => line(w::INSTALLED, w::YES_INSTALLED, Tone::Good),
        Installed::Installing(step) => with_detail(
            line(w::INSTALLED, step.label(), Tone::Plain),
            w::INSTALLING_DETAIL,
        ),
        Installed::Failed(fault) => {
            let value = match fault {
                InstallFault::WindowsNotX86_64 => w::REFUSED_WINDOWS_ARM.to_owned(),
                InstallFault::Folder => w::REFUSED_FOLDER.to_owned(),
                InstallFault::CouldNotStart(step) => {
                    format!("{}: {}", w::COULD_NOT_START, step.label())
                }
                InstallFault::StepFailed(step) => format!("{}: {}", w::STEP_FAILED, step.label()),
                InstallFault::WrongCommit => w::WRONG_COMMIT.to_owned(),
                InstallFault::WrongPython => w::WRONG_PYTHON.to_owned(),
                InstallFault::LockMismatch => w::LOCK_MISMATCH.to_owned(),
            };
            with_detail(line(w::INSTALLED, value, Tone::Bad), w::FAULT_DETAIL)
        }
    }
}

fn packages_line(packages: Packages) -> Line {
    match packages {
        Packages::HashChecked => line(w::PACKAGES, w::PACKAGES_LOCKED, Tone::Good),
        Packages::TrainingNotLocked => with_detail(
            line(w::PACKAGES, w::PACKAGES_TRAINING, Tone::Warn),
            w::PACKAGES_NOT_LOCKED_DETAIL,
        ),
        Packages::PlatformNotLocked => with_detail(
            line(w::PACKAGES, w::PACKAGES_PLATFORM, Tone::Warn),
            w::PACKAGES_NOT_LOCKED_DETAIL,
        ),
    }
}

fn state_line(status: &StudioStatus) -> Line {
    match status.engine {
        Engine::Off if !matches!(status.installed, Installed::Yes) => {
            with_detail(line(w::STATE, w::OFF, Tone::Plain), w::NEEDS_INSTALL)
        }
        Engine::Off => line(w::STATE, w::OFF, Tone::Plain),
        Engine::Launching => line(w::STATE, w::LAUNCHING, Tone::Plain),
        Engine::Starting => line(w::STATE, w::STARTING, Tone::Plain),
        Engine::Running { misses: 0 } => line(w::STATE, w::RUNNING, Tone::Good),
        Engine::Running { .. } => line(w::STATE, w::SLOW, Tone::Warn),
        Engine::Restarting => line(w::STATE, w::RESTARTING, Tone::Warn),
        Engine::GaveUp => with_detail(line(w::STATE, w::GAVE_UP, Tone::Bad), w::GAVE_UP_DETAIL),
        Engine::PortTaken => with_detail(
            line(w::STATE, w::PORT_TAKEN, Tone::Bad),
            w::PORT_TAKEN_DETAIL,
        ),
    }
}

fn keys_line(keys: Keys) -> Line {
    match keys {
        Keys::None => line(w::KEYS, w::KEYS_NONE, Tone::Plain),
        Keys::Minting => line(w::KEYS, w::KEYS_MINTING, Tone::Plain),
        Keys::Ready => line(w::KEYS, w::KEYS_READY, Tone::Good),
        Keys::AccountsInUse => with_detail(
            line(w::KEYS, w::KEYS_ACCOUNTS, Tone::Warn),
            w::KEYS_ACCOUNTS_DETAIL,
        ),
        Keys::Failed(fault) => with_detail(line(w::KEYS, w::KEYS_FAILED, Tone::Bad), fault.label()),
    }
}

/// The Engine tab's lines, in order: installed, version, what it includes,
/// whether its packages are hash-checked, state, restarts, address, keys,
/// then the folder and the logs.
#[must_use]
pub fn engine_lines(status: &StudioStatus) -> Vec<Line> {
    let mut lines = vec![
        installed_line(status.installed),
        line(
            w::VERSION,
            w::version(&status.version, &status.commit),
            Tone::Plain,
        ),
        line(w::PROFILE, status.profile.label(), Tone::Plain),
        packages_line(status.packages),
        state_line(status),
        line(
            w::RESTARTS,
            w::restarts(status.restarts),
            if status.restarts == 0 {
                Tone::Plain
            } else {
                Tone::Warn
            },
        ),
        line(w::ADDRESS, status.address.clone(), Tone::Plain),
        keys_line(status.keys),
    ];
    for (label, path) in [
        (w::FOLDER, &status.home),
        (w::INSTALL_LOG, &status.install_log),
        (w::STUDIO_LOG, &status.studio_log),
    ] {
        if let Some(path) = path {
            lines.push(line(label, path.clone(), Tone::Plain));
        }
    }
    lines
}

/// What the Engine tab's buttons may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buttons {
    /// Install (or install again) is allowed.
    pub install: bool,
    /// Start is allowed.
    pub start: bool,
    /// Stop is allowed.
    pub stop: bool,
    /// Open Studio in the browser is allowed.
    pub open: bool,
    /// Get new keys is allowed.
    pub new_keys: bool,
}

/// Which buttons are live for this status. Nothing installs while Studio
/// runs or another install runs; nothing starts before an install; the
/// browser opens only while Studio answers.
#[must_use]
pub fn buttons(status: &StudioStatus) -> Buttons {
    let installing = matches!(status.installed, Installed::Installing(_));
    let has_workspace = !matches!(status.installed, Installed::NoWorkspace);
    let installed = matches!(status.installed, Installed::Yes);
    let stopped = matches!(
        status.engine,
        Engine::Off | Engine::GaveUp | Engine::PortTaken
    );
    let running = status.engine.is_running();
    Buttons {
        install: has_workspace && !installing && stopped,
        start: installed && stopped,
        stop: !stopped,
        open: running,
        new_keys: running && !matches!(status.keys, Keys::Minting),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> StudioStatus {
        StudioStatus {
            installed: Installed::Yes,
            profile: Profile::Chat,
            packages: Packages::HashChecked,
            version: "2026.10.2".to_owned(),
            commit: "3e7898659344873423a9a09438c80d51bc056655".to_owned(),
            engine: Engine::Off,
            restarts: 0,
            address: "http://127.0.0.1:5120".to_owned(),
            keys: Keys::None,
            home: Some("/w/studio/home".to_owned()),
            install_log: Some("/w/studio/install.log".to_owned()),
            studio_log: Some("/w/studio/studio.log".to_owned()),
        }
    }

    fn find<'a>(lines: &'a [Line], label: &str) -> &'a Line {
        lines
            .iter()
            .find(|l| l.label == label)
            .unwrap_or_else(|| panic!("no {label} line"))
    }

    #[test]
    fn lines_come_in_order_with_paths_last() {
        let lines = engine_lines(&status());
        let labels: Vec<_> = lines.iter().map(|l| l.label).collect();
        assert_eq!(
            labels,
            [
                w::INSTALLED,
                w::VERSION,
                w::PROFILE,
                w::PACKAGES,
                w::STATE,
                w::RESTARTS,
                w::ADDRESS,
                w::KEYS,
                w::FOLDER,
                w::INSTALL_LOG,
                w::STUDIO_LOG
            ]
        );
        assert_eq!(find(&lines, w::VERSION).value, "2026.10.2 (3e78986)");
        assert_eq!(find(&lines, w::RESTARTS).value, "None");
    }

    #[test]
    fn no_workspace_hides_paths_and_install() {
        let mut s = status();
        s.installed = Installed::NoWorkspace;
        s.home = None;
        s.install_log = None;
        s.studio_log = None;
        let lines = engine_lines(&s);
        assert_eq!(lines.len(), 8);
        assert_eq!(find(&lines, w::INSTALLED).tone, Tone::Warn);
        let b = buttons(&s);
        assert!(!b.install && !b.start && !b.stop && !b.open);
    }

    #[test]
    fn installing_names_the_step() {
        let mut s = status();
        s.installed = Installed::Installing(Step::Install);
        let l = installed_line(s.installed);
        assert_eq!(l.value, w::STEP_INSTALL);
        assert!(!buttons(&s).install);
        assert!(!buttons(&s).start);
    }

    #[test]
    fn failures_are_bad_and_say_where() {
        let l = installed_line(Installed::Failed(InstallFault::StepFailed(Step::Verify)));
        assert_eq!(l.tone, Tone::Bad);
        assert!(l.value.contains(w::STEP_VERIFY));
        assert_eq!(l.detail.as_deref(), Some(w::FAULT_DETAIL));
        let windows = installed_line(Installed::Failed(InstallFault::WindowsNotX86_64));
        assert_eq!(windows.value, w::REFUSED_WINDOWS_ARM);
        let python = installed_line(Installed::Failed(InstallFault::WrongPython));
        assert_eq!(python.value, w::WRONG_PYTHON);
        let zoo = installed_line(Installed::Failed(InstallFault::StepFailed(Step::PinZoo)));
        assert!(zoo.value.contains(w::STEP_PIN_ZOO));
        let lock = installed_line(Installed::Failed(InstallFault::LockMismatch));
        assert_eq!(lock.value, w::LOCK_MISMATCH);
        assert_eq!(lock.tone, Tone::Bad);
        let step = installed_line(Installed::Failed(InstallFault::StepFailed(
            Step::HashInstall,
        )));
        assert!(step.value.contains(w::STEP_HASH_INSTALL));
    }

    #[test]
    fn the_packages_line_says_whether_they_are_hash_checked() {
        let checked = packages_line(Packages::HashChecked);
        assert_eq!(
            (checked.value.as_str(), checked.tone),
            (w::PACKAGES_LOCKED, Tone::Good)
        );
        assert_eq!(checked.detail, None);
        for (packages, value) in [
            (Packages::TrainingNotLocked, w::PACKAGES_TRAINING),
            (Packages::PlatformNotLocked, w::PACKAGES_PLATFORM),
        ] {
            let l = packages_line(packages);
            assert_eq!(l.value, value);
            assert_eq!(l.tone, Tone::Warn);
            assert_eq!(l.detail.as_deref(), Some(w::PACKAGES_NOT_LOCKED_DETAIL));
        }
        let mut s = status();
        s.installed = Installed::Installing(Step::CheckLock);
        assert_eq!(installed_line(s.installed).value, w::STEP_CHECK_LOCK);
    }

    #[test]
    fn states_take_their_tones() {
        let mut s = status();
        for (engine, value, tone) in [
            (Engine::Off, w::OFF, Tone::Plain),
            (Engine::Launching, w::LAUNCHING, Tone::Plain),
            (Engine::Starting, w::STARTING, Tone::Plain),
            (Engine::Running { misses: 0 }, w::RUNNING, Tone::Good),
            (Engine::Running { misses: 2 }, w::SLOW, Tone::Warn),
            (Engine::Restarting, w::RESTARTING, Tone::Warn),
            (Engine::GaveUp, w::GAVE_UP, Tone::Bad),
            (Engine::PortTaken, w::PORT_TAKEN, Tone::Bad),
        ] {
            s.engine = engine;
            let l = state_line(&s);
            assert_eq!((l.value.as_str(), l.tone), (value, tone), "{engine:?}");
        }
    }

    #[test]
    fn restarts_are_counted_and_warned() {
        let mut s = status();
        s.restarts = 2;
        let lines = engine_lines(&s);
        let l = find(&lines, w::RESTARTS);
        assert_eq!(l.value, "2 in the last 30 minutes");
        assert_eq!(l.tone, Tone::Warn);
    }

    #[test]
    fn keys_say_why() {
        assert_eq!(keys_line(Keys::Ready).tone, Tone::Good);
        let several = keys_line(Keys::AccountsInUse);
        assert_eq!(several.tone, Tone::Warn);
        assert_eq!(several.detail.as_deref(), Some(w::KEYS_ACCOUNTS_DETAIL));
        let failed = keys_line(Keys::Failed(KeyFault::Refused));
        assert_eq!(failed.tone, Tone::Bad);
        assert_eq!(failed.detail.as_deref(), Some(w::KEY_REFUSED));
    }

    #[test]
    fn buttons_follow_the_state() {
        let mut s = status();
        let off = buttons(&s);
        assert!(off.install && off.start && !off.stop && !off.open && !off.new_keys);

        s.engine = Engine::Running { misses: 0 };
        s.keys = Keys::Ready;
        let running = buttons(&s);
        assert!(!running.install && !running.start && running.stop && running.open);
        assert!(running.new_keys);

        s.keys = Keys::Minting;
        assert!(!buttons(&s).new_keys);

        s.engine = Engine::Starting;
        let starting = buttons(&s);
        assert!(starting.stop && !starting.open && !starting.start);

        s.engine = Engine::PortTaken;
        let taken = buttons(&s);
        assert!(taken.start && !taken.stop);

        s.engine = Engine::Off;
        s.installed = Installed::No;
        let fresh = buttons(&s);
        assert!(fresh.install && !fresh.start);
    }
}
