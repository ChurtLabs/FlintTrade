//! Installing the pinned Studio, as a list of steps.
//!
//! The install is data: [`InstallPlan::steps`] returns the commands, their
//! arguments, their environment and their folder, and whoever installs runs
//! them in order through a [`Runner`], stopping at the first that fails.
//! Building the plan touches nothing, so tests can check it exactly.
//!
//! The steps fetch Unsloth's source, check out [`UNSLOTH_COMMIT`], check
//! that the checkout really is that commit, and run that commit's own
//! installer from the checkout: `install.sh --local` on Linux and macOS,
//! `install.ps1 --local` through Windows PowerShell on Windows. The installer
//! is told where to install (`UNSLOTH_STUDIO_HOME`, inside FlintTrade's
//! workspace, so it never touches the user's own `.unsloth` folder), not to
//! start Studio when it finishes (`UNSLOTH_SKIP_AUTOSTART`), which
//! unsloth-zoo commit to take (`UNSLOTH_ZOO_REF`) and to keep its download
//! cache inside that folder.
//!
//! ## unsloth-zoo on Windows
//!
//! The pinned `install.ps1` does not read `UNSLOTH_ZOO_REF`: it installs
//! `unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo`, the main
//! branch, whatever it holds that day. It does pass a caller's `UV_OVERRIDE`
//! on to every uv command it runs, so on Windows the plan adds two things:
//!
//! 1. the installer runs with `UV_OVERRIDE` naming a file that holds
//!    [`UNSLOTH_ZOO_REQUIREMENT`] (unsloth-zoo at [`UNSLOTH_ZOO_COMMIT`]),
//!    which replaces every requirement on unsloth-zoo, the git one
//!    included, so the installer itself fetches the pinned commit. uv splits
//!    `UV_OVERRIDE` on spaces, so this is left out when that file's path has
//!    a space in it ([`InstallPlan::zoo_override`]);
//! 2. after the installer, FlintTrade installs unsloth-zoo at the pinned
//!    commit itself ([`Purpose::PinZoo`]), the same command `install.sh`
//!    runs with `UNSLOTH_ZOO_REF`, so the commit is the pinned one even when
//!    the override was left out or the installer fell back to pip, which
//!    knows no `UV_OVERRIDE`.
//!
//! The freeze check below then requires unsloth-zoo at the pinned commit.
//! Windows on Arm is refused: its installer resolves PyTorch through
//! overrides and wheelhouses of its own, and there is no lock for it.
//!
//! ## The hashed lock
//!
//! Where FlintTrade has a hashed lock ([`crate::lock`]: the chat-only profile
//! on Linux x86-64, Apple Silicon and Windows x86-64), four things are added:
//!
//! 1. the installer runs with `UV_EXCLUDE_NEWER` set to the lock's date, so
//!    its own resolution lands on the lock's versions;
//! 2. the environment's Python is checked to be the lock's (3.13): the
//!    Windows installer takes any Python 3.11 to 3.13 it finds on the
//!    computer before it asks uv for one;
//! 3. FlintTrade then reinstalls every locked package with
//!    `uv pip install --require-hashes --no-deps --reinstall`, from a lock
//!    file the runner writes into Studio's home and with a uv cache of its
//!    own there, so every PyPI package is the locked bytes;
//! 4. `uv pip freeze` is compared with the lock ([`crate::lock::check_freeze`]),
//!    and any package missing, extra or at another version stops the install.
//!
//! Elsewhere (the training profile, Linux on Arm, Intel Macs) there is no
//! lock yet, and the plan is the installer alone, exactly as before (on
//! Windows, with the unsloth-zoo steps above): [`InstallPlan::hash_check`]
//! says so, and the desk shows it.
//!
//! ## Finding uv
//!
//! FlintTrade's uv steps run uv the way the installer leaves it: the pinned
//! installer uses a `uv` already on `PATH` when it is new enough, and
//! otherwise downloads its pinned uv (checking its SHA-256) into
//! `UV_INSTALL_DIR`, `UV_UNMANAGED_INSTALL`, `XDG_BIN_HOME`,
//! `$XDG_DATA_HOME/../bin` or `~/.local/bin`, the first that is set (on
//! Windows it may also take uv from winget, whose links are in
//! `%LOCALAPPDATA%\Microsoft\WinGet\Links`). Studio's own environment holds
//! no uv, and a folder the installer adds to the user's `PATH` is not on the
//! desk's. So the steps take `uv` from those folders when it is there, and
//! from `PATH` otherwise ([`UV_SH`], [`UV_PS`]).

use std::path::{Path, PathBuf};

use crate::lock::{self, FreezeMismatch, Lock};
use crate::pin::{
    STUDIO_LOCK_EXCLUDE_NEWER, UNSLOTH_COMMIT, UNSLOTH_REPO, UNSLOTH_ZOO_COMMIT,
    UNSLOTH_ZOO_REQUIREMENT,
};

/// The shell script the uv steps run uv through on Linux and macOS: the uv
/// the pinned installer downloads, from the folder it downloads it to, else
/// the `uv` on `PATH`, which is the one the installer used. Its arguments are
/// uv's.
pub const UV_SH: &str = r#"d="${UV_INSTALL_DIR:-${UV_UNMANAGED_INSTALL:-${XDG_BIN_HOME:-}}}"
if [ -z "$d" ] && [ -n "${XDG_DATA_HOME:-}" ]; then d="$XDG_DATA_HOME/../bin"; fi
if [ -z "$d" ] && [ -n "${HOME:-}" ]; then d="$HOME/.local/bin"; fi
if [ -n "$d" ] && [ -x "$d/uv" ]; then exec "$d/uv" "$@"; fi
exec uv "$@""#;

/// The Windows PowerShell the uv steps run uv through on Windows, before
/// uv's own arguments: it sets `$uv` to the uv in the folder the pinned
/// installer downloads it to, else winget's, else `uv` from `PATH`. Single
/// quotes only, so it passes through the command line untouched.
pub const UV_PS: &str = "$d = $null; \
foreach ($c in @($env:UV_INSTALL_DIR, $env:UV_UNMANAGED_INSTALL, $env:XDG_BIN_HOME)) { if ($c) { $d = $c; break } }; \
if (-not $d -and $env:XDG_DATA_HOME) { $d = Join-Path $env:XDG_DATA_HOME '..\\bin' }; \
if (-not $d -and $env:USERPROFILE) { $d = Join-Path $env:USERPROFILE '.local\\bin' }; \
$w = $null; if ($env:LOCALAPPDATA) { $w = Join-Path $env:LOCALAPPDATA 'Microsoft\\WinGet\\Links' }; \
$uv = 'uv'; \
foreach ($c in @($d, $w)) { if ($c -and (Test-Path -LiteralPath (Join-Path $c 'uv.exe') -PathType Leaf)) { $uv = Join-Path $c 'uv.exe'; break } }; ";

/// Windows PowerShell, which every Windows 10 and 11 has. Found by the
/// system's own search, which looks in the system folders before `PATH`.
pub const POWERSHELL: &str = "powershell.exe";

/// What every Windows PowerShell step passes first: no banner, no profile
/// scripts, never a prompt.
const POWERSHELL_ARGS: [&str; 3] = ["-NoLogo", "-NoProfile", "-NonInteractive"];

/// Asks the environment's Python for its version, as `3.13`.
pub const PYTHON_VERSION_CODE: &str = "import sys; print('%d.%d' % sys.version_info[:2])";

/// `text` as a PowerShell single-quoted string. PowerShell also takes the
/// typographic single quotes as quotes, so those are doubled too.
#[must_use]
pub fn powershell_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// The `-Command` text that runs uv with `args` through [`UV_PS`] and exits
/// with uv's exit code.
#[must_use]
pub fn uv_powershell(args: &[&str]) -> String {
    let quoted: Vec<String> = args.iter().map(|a| powershell_quote(a)).collect();
    format!("{UV_PS}& $uv {}; exit $LASTEXITCODE", quoted.join(" "))
}

/// What the install includes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Chat and model loading through llama.cpp, without PyTorch: small and
    /// enough for the Assistant. FlintTrade's default.
    ChatOnly,
    /// Also PyTorch, for training. Large, and needs a supported GPU.
    Training,
}

/// The computer's system, as far as the installer is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// Linux, through `install.sh`.
    Linux,
    /// macOS, through `install.sh`.
    MacOs,
    /// Windows, through `install.ps1`.
    Windows,
}

/// The computer's processor, as far as the lock is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    /// x86-64.
    X86_64,
    /// 64-bit Arm, including Apple Silicon.
    Aarch64,
    /// Anything else.
    Other,
}

/// Why an install is not hash-checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotLocked {
    /// The training profile: PyTorch and its index have no lock yet.
    Training,
    /// No lock for this system and processor yet (Linux on Arm, Intel Macs,
    /// Windows on Arm).
    Platform,
}

/// Whether an install is checked against FlintTrade's hashed lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashCheck {
    /// Every PyPI package is reinstalled from this lock with its hashes, and
    /// the environment is compared with it.
    Locked(&'static Lock),
    /// The installer alone, as upstream ships it.
    NotLocked(NotLocked),
}

/// Whether an install of `profile` is checked against a lock: only the
/// chat-only profile on Linux x86-64, macOS on Apple Silicon and Windows
/// x86-64 for now.
#[must_use]
pub fn hash_check(profile: Profile, system: System, arch: Arch) -> HashCheck {
    if profile == Profile::Training {
        return HashCheck::NotLocked(NotLocked::Training);
    }
    match (system, arch) {
        (System::Linux, Arch::X86_64) => HashCheck::Locked(&lock::LINUX_X86_64),
        (System::MacOs, Arch::Aarch64) => HashCheck::Locked(&lock::MACOS_ARM64),
        (System::Windows, Arch::X86_64) => HashCheck::Locked(&lock::WINDOWS_X86_64),
        _ => HashCheck::NotLocked(NotLocked::Platform),
    }
}

/// Why no plan was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanRefused {
    /// Windows on a processor other than x86-64: the pinned Windows
    /// installer has a path of its own there that FlintTrade has not pinned.
    WindowsNotX86_64,
    /// A folder was not absolute.
    RelativeFolder,
}

/// One command of the install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What the step is for, for the progress list.
    pub purpose: Purpose,
    /// The program: a name found on `PATH`, or a full path.
    pub program: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// Variables added to the environment it inherits.
    pub env: Vec<(&'static str, String)>,
    /// The folder it runs in.
    pub cwd: PathBuf,
    /// When set, the step succeeds only if its standard output, trimmed, is
    /// exactly this.
    pub expect_stdout: Option<&'static str>,
    /// When set, the step succeeds only if its standard output, read as
    /// `uv pip freeze`, matches this lock ([`lock::check_freeze`]).
    pub check_freeze: Option<&'static Lock>,
    /// A file the runner writes before it starts the program, creating its
    /// folder. Building the plan writes nothing.
    pub write_first: Option<StepFile>,
}

impl Step {
    /// Whether the runner must return the program's standard output.
    #[must_use]
    pub const fn captures_stdout(&self) -> bool {
        self.expect_stdout.is_some() || self.check_freeze.is_some()
    }
}

/// A file a step needs, written by the runner just before the step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFile {
    /// Where.
    pub path: PathBuf,
    /// What.
    pub text: &'static str,
}

/// The stages of the install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Fetch Unsloth's history, without file contents yet.
    Fetch,
    /// Check out the pinned commit.
    CheckOut,
    /// Check that the checkout is the pinned commit.
    Verify,
    /// Run the pinned installer.
    Install,
    /// Install unsloth-zoo at the pinned commit (Windows, where the
    /// installer cannot be told which).
    PinZoo,
    /// Check that the environment's Python is the lock's.
    CheckPython,
    /// Reinstall every locked package from FlintTrade's lock, hashes checked.
    HashInstall,
    /// Compare the installed packages with the lock.
    CheckLock,
}

/// The install of one Studio into one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    /// Where Unsloth's source is checked out.
    pub source: PathBuf,
    /// Studio's home: its virtual environment, its `bin` launchers, its
    /// settings, keys and models.
    pub home: PathBuf,
    /// What the install includes.
    pub profile: Profile,
}

/// The file the runner writes for the Windows installer's `UV_OVERRIDE`: a
/// comment, then [`UNSLOTH_ZOO_REQUIREMENT`].
pub const ZOO_OVERRIDE_TEXT: &str = concat!(
    "# Written by FlintTrade: the pinned unsloth-zoo commit, for every uv\n",
    "# command of the pinned install.ps1 (see crates/studio/src/install.rs).\n",
    crate::pin::zoo_requirement!(),
    "\n",
);

impl InstallPlan {
    /// A plan for the FlintTrade workspace at `workspace`: the source in
    /// `studio/src` and Studio's home in `studio/home`.
    #[must_use]
    pub fn in_workspace(workspace: &Path, profile: Profile) -> Self {
        let root = workspace.join("studio");
        Self {
            source: root.join("src"),
            home: root.join("home"),
            profile,
        }
    }

    /// The Python of Studio's virtual environment, where the installer puts
    /// it: `$UNSLOTH_STUDIO_HOME/unsloth_studio`, then `bin/python`, or
    /// `Scripts\python.exe` on Windows.
    #[must_use]
    pub fn venv_python(&self, system: System) -> PathBuf {
        let venv = self.home.join("unsloth_studio");
        match system {
            System::Windows => venv.join("Scripts").join("python.exe"),
            System::Linux | System::MacOs => venv.join("bin").join("python"),
        }
    }

    /// Where the runner writes the lock for the hashed reinstall.
    #[must_use]
    pub fn lock_file(&self) -> PathBuf {
        self.home.join("flinttrade").join("studio-lock.txt")
    }

    /// The uv cache of FlintTrade's own uv steps, apart from the installer's,
    /// so every locked file is fetched again and checked.
    #[must_use]
    pub fn lock_cache(&self) -> PathBuf {
        self.home.join("flinttrade").join("uv-cache")
    }

    /// Where the runner writes the Windows installer's `UV_OVERRIDE` file:
    /// beside Studio's home rather than in it, so the installer still finds
    /// its home new. `None` when the path has whitespace in it, which uv
    /// would split `UV_OVERRIDE` at; [`Purpose::PinZoo`] still installs the
    /// pinned unsloth-zoo then.
    #[must_use]
    pub fn zoo_override(&self) -> Option<PathBuf> {
        let folder = self.home.parent().unwrap_or(&self.home);
        let path = folder.join("flinttrade-zoo-override.txt");
        (!path.to_string_lossy().chars().any(char::is_whitespace)).then_some(path)
    }

    /// Whether this install is checked against a lock ([`hash_check`]).
    #[must_use]
    pub fn hash_check(&self, system: System, arch: Arch) -> HashCheck {
        hash_check(self.profile, system, arch)
    }

    /// The steps, in order.
    ///
    /// # Errors
    ///
    /// [`PlanRefused`] on Windows other than x86-64, or when a folder is not
    /// absolute.
    pub fn steps(&self, system: System, arch: Arch) -> Result<Vec<Step>, PlanRefused> {
        if system == System::Windows && arch != Arch::X86_64 {
            return Err(PlanRefused::WindowsNotX86_64);
        }
        if !self.source.is_absolute() || !self.home.is_absolute() {
            return Err(PlanRefused::RelativeFolder);
        }
        let parent = self.source.parent().unwrap_or(&self.source).to_path_buf();
        let source = self.source.to_string_lossy().into_owned();
        let locked = match self.hash_check(system, arch) {
            HashCheck::Locked(lock) => Some(lock),
            HashCheck::NotLocked(_) => None,
        };
        let git = |purpose: Purpose, args: Vec<String>, cwd: PathBuf| Step {
            purpose,
            program: "git".to_owned(),
            args,
            env: Vec::new(),
            cwd,
            expect_stdout: None,
            check_freeze: None,
            write_first: None,
        };
        let mut fetch = git(
            Purpose::Fetch,
            vec![
                "clone".to_owned(),
                "--filter=blob:none".to_owned(),
                "--no-checkout".to_owned(),
                UNSLOTH_REPO.to_owned(),
                source.clone(),
            ],
            parent,
        );
        if system == System::Windows {
            // Git for Windows turns line endings into CRLF by default; the
            // checkout is kept byte for byte as committed.
            fetch.args.splice(
                1..1,
                ["--config".to_owned(), "core.autocrlf=false".to_owned()],
            );
        }
        let mut verify = git(
            Purpose::Verify,
            vec![
                "-C".to_owned(),
                source.clone(),
                "rev-parse".to_owned(),
                "HEAD".to_owned(),
            ],
            self.source.clone(),
        );
        verify.expect_stdout = Some(UNSLOTH_COMMIT);
        let mut steps = vec![
            fetch,
            git(
                Purpose::CheckOut,
                vec![
                    "-C".to_owned(),
                    source,
                    "checkout".to_owned(),
                    "--detach".to_owned(),
                    UNSLOTH_COMMIT.to_owned(),
                ],
                self.source.clone(),
            ),
            verify,
            self.install_step(system, locked.is_some()),
        ];
        if system == System::Windows {
            steps.push(self.pin_zoo_step(locked.is_some()));
        }
        if let Some(lock) = locked {
            steps.extend(self.lock_steps(system, lock));
        }
        Ok(steps)
    }

    /// The pinned installer, run from the checkout.
    fn install_step(&self, system: System, locked: bool) -> Step {
        let mut env = vec![
            (
                "UNSLOTH_STUDIO_HOME",
                self.home.to_string_lossy().into_owned(),
            ),
            ("UNSLOTH_SKIP_AUTOSTART", "1".to_owned()),
            // install.sh reads it; on Windows install.ps1 does not, but the
            // Python stack setup it hands over to reads it when it repairs
            // unsloth-zoo.
            ("UNSLOTH_ZOO_REF", UNSLOTH_ZOO_COMMIT.to_owned()),
        ];
        if locked {
            env.push(("UV_EXCLUDE_NEWER", STUDIO_LOCK_EXCLUDE_NEWER.to_owned()));
        }
        let flags = ["--local", "--isolated-uv-cache"];
        let no_torch = (self.profile == Profile::ChatOnly).then_some("--no-torch");
        let (program, args, write_first) = match system {
            System::Linux | System::MacOs => {
                let args = ["./install.sh"]
                    .into_iter()
                    .chain(flags)
                    .chain(no_torch)
                    .map(str::to_owned)
                    .collect();
                ("sh".to_owned(), args, None)
            }
            System::Windows => {
                let script = self.source.join("install.ps1");
                // Unsloth's own desktop app starts install.ps1 the same way:
                // RemoteSigned runs a script that git wrote, and never one
                // downloaded through a browser.
                let args = POWERSHELL_ARGS
                    .into_iter()
                    .chain(["-ExecutionPolicy", "RemoteSigned", "-File"])
                    .map(str::to_owned)
                    .chain([script.to_string_lossy().into_owned()])
                    .chain(flags.into_iter().chain(no_torch).map(str::to_owned))
                    .collect();
                let write_first = self.zoo_override().map(|path| {
                    env.push(("UV_OVERRIDE", path.to_string_lossy().into_owned()));
                    StepFile {
                        path,
                        text: ZOO_OVERRIDE_TEXT,
                    }
                });
                (POWERSHELL.to_owned(), args, write_first)
            }
        };
        Step {
            purpose: Purpose::Install,
            program,
            args,
            env,
            cwd: self.source.clone(),
            expect_stdout: None,
            check_freeze: None,
            write_first,
        }
    }

    /// A step that runs uv with `args` the way the installer leaves it.
    fn uv_step(&self, system: System, purpose: Purpose, args: &[&str]) -> Step {
        let (program, all) = match system {
            System::Linux | System::MacOs => {
                let mut all = vec![
                    "-c".to_owned(),
                    UV_SH.to_owned(),
                    "flinttrade-uv".to_owned(),
                ];
                all.extend(args.iter().map(|a| (*a).to_owned()));
                ("sh".to_owned(), all)
            }
            System::Windows => {
                let mut all: Vec<String> = POWERSHELL_ARGS.map(str::to_owned).to_vec();
                all.push("-Command".to_owned());
                all.push(uv_powershell(args));
                (POWERSHELL.to_owned(), all)
            }
        };
        Step {
            purpose,
            program,
            args: all,
            env: vec![(
                "UV_CACHE_DIR",
                self.lock_cache().to_string_lossy().into_owned(),
            )],
            cwd: self.home.clone(),
            expect_stdout: None,
            check_freeze: None,
            write_first: None,
        }
    }

    /// unsloth-zoo at the pinned commit over whatever the Windows installer
    /// left: the overlay `install.sh` runs with `UNSLOTH_ZOO_REF`.
    fn pin_zoo_step(&self, locked: bool) -> Step {
        let python = self.venv_python(System::Windows);
        let python = python.to_string_lossy();
        let mut step = self.uv_step(
            System::Windows,
            Purpose::PinZoo,
            &[
                "pip",
                "install",
                "--python",
                &python,
                "--no-deps",
                "--reinstall-package",
                "unsloth-zoo",
                UNSLOTH_ZOO_REQUIREMENT,
            ],
        );
        if locked {
            // Its build backend comes from PyPI: at the lock's date too.
            step.env
                .push(("UV_EXCLUDE_NEWER", STUDIO_LOCK_EXCLUDE_NEWER.to_owned()));
        }
        step
    }

    /// The Python check, the hashed reinstall and the check after it.
    fn lock_steps(&self, system: System, lock: &'static Lock) -> [Step; 3] {
        let python = self.venv_python(system).to_string_lossy().into_owned();
        let lock_file = self.lock_file().to_string_lossy().into_owned();
        let check_python = Step {
            purpose: Purpose::CheckPython,
            program: python.clone(),
            args: vec!["-c".to_owned(), PYTHON_VERSION_CODE.to_owned()],
            env: Vec::new(),
            cwd: self.home.clone(),
            expect_stdout: Some(lock.python),
            check_freeze: None,
            write_first: None,
        };
        let mut reinstall = self.uv_step(
            system,
            Purpose::HashInstall,
            &[
                "pip",
                "install",
                "--python",
                &python,
                "--require-hashes",
                "--no-deps",
                "--reinstall",
                "-r",
                &lock_file,
            ],
        );
        reinstall.write_first = Some(StepFile {
            path: self.lock_file(),
            text: lock.text,
        });
        let mut check = self.uv_step(
            system,
            Purpose::CheckLock,
            &["pip", "freeze", "--python", &python],
        );
        check.check_freeze = Some(lock);
        [check_python, reinstall, check]
    }
}

/// What running one step gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepOutput {
    /// Whether the program exited with success.
    pub success: bool,
    /// Its standard output.
    pub stdout: String,
}

/// Runs a step's program. The desk's runner starts a real process; tests
/// pass a fake.
pub trait Runner {
    /// Runs `step` and waits for it: writes [`Step::write_first`] first when
    /// it is set, and returns the standard output when
    /// [`Step::captures_stdout`].
    ///
    /// # Errors
    ///
    /// A text saying why the program could not be started.
    fn run(&mut self, step: &Step) -> Result<StepOutput, String>;
}

/// Why an install stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallFailed {
    /// No plan for this computer.
    Refused(PlanRefused),
    /// A program could not be started.
    CouldNotStart {
        /// The step it was.
        purpose: Purpose,
        /// The runner's reason.
        reason: String,
    },
    /// A program exited with failure.
    StepFailed(Purpose),
    /// The checkout is not the pinned commit.
    WrongCommit {
        /// What `git rev-parse HEAD` printed, trimmed.
        found: String,
    },
    /// Studio's environment runs another Python than the lock is for.
    WrongPython {
        /// The version it printed, trimmed.
        found: String,
    },
    /// The installed packages are not the lock's.
    LockMismatch(FreezeMismatch),
}

/// Runs every step in order, stopping at the first that fails.
///
/// # Errors
///
/// [`InstallFailed`] with the step that stopped the install.
pub fn run(
    plan: &InstallPlan,
    system: System,
    arch: Arch,
    runner: &mut dyn Runner,
) -> Result<(), InstallFailed> {
    let steps = plan.steps(system, arch).map_err(InstallFailed::Refused)?;
    for step in &steps {
        let output = runner
            .run(step)
            .map_err(|reason| InstallFailed::CouldNotStart {
                purpose: step.purpose,
                reason,
            })?;
        if !output.success {
            return Err(InstallFailed::StepFailed(step.purpose));
        }
        if let Some(wanted) = step.expect_stdout {
            let found = output.stdout.trim();
            if found != wanted {
                let found = found.to_owned();
                return Err(if step.purpose == Purpose::CheckPython {
                    InstallFailed::WrongPython { found }
                } else {
                    InstallFailed::WrongCommit { found }
                });
            }
        }
        if let Some(lock) = step.check_freeze {
            let expected = lock::Freeze {
                lock,
                source: &plan.source,
            };
            lock::check_freeze(&output.stdout, expected).map_err(InstallFailed::LockMismatch)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pin::{DIFFUSERS_MAIN_COMMIT, STUDIO_LOCK_EXCLUDE_NEWER};

    fn plan(profile: Profile) -> InstallPlan {
        InstallPlan::in_workspace(Path::new("/w"), profile)
    }

    fn has_env(step: &Step, key: &str) -> bool {
        step.env.iter().any(|(k, _)| *k == key)
    }

    fn env<'a>(step: &'a Step, key: &str) -> Option<&'a str> {
        step.env
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn the_install_runs_the_pinned_installer_with_the_pinned_zoo() {
        let steps = plan(Profile::ChatOnly)
            .steps(System::Linux, Arch::X86_64)
            .unwrap();
        let purposes: Vec<_> = steps.iter().map(|s| s.purpose).collect();
        assert_eq!(
            purposes,
            [
                Purpose::Fetch,
                Purpose::CheckOut,
                Purpose::Verify,
                Purpose::Install,
                Purpose::CheckPython,
                Purpose::HashInstall,
                Purpose::CheckLock,
            ]
        );
        assert!(!steps[0].args.iter().any(|a| a.contains("autocrlf")));
        assert!(steps[1].args.contains(&UNSLOTH_COMMIT.to_owned()));
        assert_eq!(steps[2].expect_stdout, Some(UNSLOTH_COMMIT));
        let install = &steps[3];
        assert_eq!(install.program, "sh");
        assert_eq!(
            install.args,
            [
                "./install.sh",
                "--local",
                "--isolated-uv-cache",
                "--no-torch"
            ]
        );
        assert_eq!(install.cwd, Path::new("/w/studio/src"));
        for wanted in [
            ("UNSLOTH_ZOO_REF", UNSLOTH_ZOO_COMMIT),
            ("UNSLOTH_STUDIO_HOME", "/w/studio/home"),
            ("UNSLOTH_SKIP_AUTOSTART", "1"),
            ("UV_EXCLUDE_NEWER", STUDIO_LOCK_EXCLUDE_NEWER),
        ] {
            assert_eq!(env(install, wanted.0), Some(wanted.1), "{wanted:?}");
        }
        assert!(!has_env(install, "UV_OVERRIDE"));
        assert!(install.write_first.is_none() && install.check_freeze.is_none());
    }

    #[test]
    fn a_locked_install_checks_python_reinstalls_the_lock_with_hashes_then_checks_it() {
        let plan = plan(Profile::ChatOnly);
        let steps = plan.steps(System::Linux, Arch::X86_64).unwrap();
        let python = &steps[4];
        assert_eq!(python.program, "/w/studio/home/unsloth_studio/bin/python");
        assert_eq!(python.args, ["-c", PYTHON_VERSION_CODE]);
        assert_eq!(python.expect_stdout, Some("3.13"));
        assert!(python.captures_stdout());

        let reinstall = &steps[5];
        assert_eq!(reinstall.program, "sh");
        assert_eq!(reinstall.args[0], "-c");
        assert_eq!(reinstall.args[1], UV_SH);
        assert_eq!(
            reinstall.args[3..],
            [
                "pip",
                "install",
                "--python",
                "/w/studio/home/unsloth_studio/bin/python",
                "--require-hashes",
                "--no-deps",
                "--reinstall",
                "-r",
                "/w/studio/home/flinttrade/studio-lock.txt",
            ]
        );
        assert_eq!(
            reinstall.env,
            [(
                "UV_CACHE_DIR",
                "/w/studio/home/flinttrade/uv-cache".to_owned()
            )]
        );
        // The runner writes the lock; building the plan wrote nothing.
        let file = reinstall
            .write_first
            .as_ref()
            .expect("the lock is written first");
        assert_eq!(file.path, plan.lock_file());
        assert_eq!(file.text, lock::LINUX_X86_64.text);
        assert!(!file.path.exists());
        assert!(!reinstall.captures_stdout());

        let check = &steps[6];
        assert_eq!(
            check.args[3..],
            [
                "pip",
                "freeze",
                "--python",
                "/w/studio/home/unsloth_studio/bin/python"
            ]
        );
        assert_eq!(check.check_freeze, Some(&lock::LINUX_X86_64));
        assert!(check.captures_stdout());
        assert!(check.write_first.is_none());

        let mac = plan.steps(System::MacOs, Arch::Aarch64).unwrap();
        assert_eq!(mac[6].check_freeze, Some(&lock::MACOS_ARM64));
    }

    #[test]
    fn the_chat_profile_on_linux_x86_apple_silicon_and_windows_x86_is_locked() {
        let chat = plan(Profile::ChatOnly);
        for (system, arch, lock) in [
            (System::Linux, Arch::X86_64, &lock::LINUX_X86_64),
            (System::MacOs, Arch::Aarch64, &lock::MACOS_ARM64),
            (System::Windows, Arch::X86_64, &lock::WINDOWS_X86_64),
        ] {
            assert_eq!(chat.hash_check(system, arch), HashCheck::Locked(lock));
        }
        for (system, arch) in [
            (System::Linux, Arch::Aarch64),
            (System::MacOs, Arch::X86_64),
            (System::Linux, Arch::Other),
            (System::Windows, Arch::Aarch64),
        ] {
            assert_eq!(
                chat.hash_check(system, arch),
                HashCheck::NotLocked(NotLocked::Platform),
                "{system:?} {arch:?}"
            );
        }
        for system in [System::Linux, System::Windows] {
            assert_eq!(
                plan(Profile::Training).hash_check(system, Arch::X86_64),
                HashCheck::NotLocked(NotLocked::Training)
            );
        }
    }

    #[test]
    fn an_unlocked_install_is_the_installer_alone_as_before() {
        for (profile, system, arch) in [
            (Profile::Training, System::Linux, Arch::X86_64),
            (Profile::ChatOnly, System::Linux, Arch::Aarch64),
            (Profile::ChatOnly, System::MacOs, Arch::X86_64),
        ] {
            let steps = plan(profile).steps(system, arch).unwrap();
            assert_eq!(steps.len(), 4, "{profile:?} {system:?} {arch:?}");
            assert_eq!(steps[3].purpose, Purpose::Install);
            assert!(!has_env(&steps[3], "UV_EXCLUDE_NEWER"));
            assert!(
                steps
                    .iter()
                    .all(|s| s.write_first.is_none() && s.check_freeze.is_none())
            );
        }
    }

    #[test]
    fn a_training_install_keeps_pytorch() {
        for (system, arch, at) in [
            (System::MacOs, Arch::Aarch64, 3),
            (System::Windows, Arch::X86_64, 3),
        ] {
            let steps = plan(Profile::Training).steps(system, arch).unwrap();
            assert_eq!(steps[at].purpose, Purpose::Install);
            assert!(!steps[at].args.iter().any(|a| a == "--no-torch"));
        }
    }

    #[test]
    fn on_windows_the_pinned_install_ps1_runs_then_the_pinned_zoo_then_the_lock() {
        let plan = plan(Profile::ChatOnly);
        let steps = plan.steps(System::Windows, Arch::X86_64).unwrap();
        let purposes: Vec<_> = steps.iter().map(|s| s.purpose).collect();
        assert_eq!(
            purposes,
            [
                Purpose::Fetch,
                Purpose::CheckOut,
                Purpose::Verify,
                Purpose::Install,
                Purpose::PinZoo,
                Purpose::CheckPython,
                Purpose::HashInstall,
                Purpose::CheckLock,
            ]
        );
        // The checkout is byte for byte as committed.
        assert_eq!(
            steps[0].args[..3],
            ["clone", "--config", "core.autocrlf=false"]
        );
        assert_eq!(steps[2].expect_stdout, Some(UNSLOTH_COMMIT));

        let install = &steps[3];
        assert_eq!(install.program, POWERSHELL);
        assert_eq!(
            install.args,
            [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "RemoteSigned",
                "-File",
                "/w/studio/src/install.ps1",
                "--local",
                "--isolated-uv-cache",
                "--no-torch",
            ]
        );
        assert!(!install.args.iter().any(|a| a == "Bypass" || a == "--tauri"));
        assert_eq!(install.cwd, Path::new("/w/studio/src"));
        for wanted in [
            ("UNSLOTH_STUDIO_HOME", "/w/studio/home"),
            ("UNSLOTH_SKIP_AUTOSTART", "1"),
            ("UNSLOTH_ZOO_REF", UNSLOTH_ZOO_COMMIT),
            ("UV_EXCLUDE_NEWER", STUDIO_LOCK_EXCLUDE_NEWER),
            ("UV_OVERRIDE", "/w/studio/flinttrade-zoo-override.txt"),
        ] {
            assert_eq!(env(install, wanted.0), Some(wanted.1), "{wanted:?}");
        }
        // The override file is written by the runner, outside Studio's home.
        let file = install.write_first.as_ref().expect("the override file");
        assert_eq!(
            file.path,
            Path::new("/w/studio/flinttrade-zoo-override.txt")
        );
        assert!(!file.path.starts_with(&plan.home));
        assert_eq!(
            file.text.lines().last(),
            Some(UNSLOTH_ZOO_REQUIREMENT),
            "{}",
            file.text
        );
        assert!(
            file.text
                .lines()
                .all(|l| l.starts_with('#') || l == UNSLOTH_ZOO_REQUIREMENT)
        );

        let zoo = &steps[4];
        assert_eq!(zoo.program, POWERSHELL);
        assert_eq!(
            zoo.args,
            [
                "-NoLogo".to_owned(),
                "-NoProfile".to_owned(),
                "-NonInteractive".to_owned(),
                "-Command".to_owned(),
                uv_powershell(&[
                    "pip",
                    "install",
                    "--python",
                    "/w/studio/home/unsloth_studio/Scripts/python.exe",
                    "--no-deps",
                    "--reinstall-package",
                    "unsloth-zoo",
                    UNSLOTH_ZOO_REQUIREMENT,
                ]),
            ]
        );
        assert_eq!(
            env(zoo, "UV_CACHE_DIR"),
            Some("/w/studio/home/flinttrade/uv-cache")
        );
        assert_eq!(
            env(zoo, "UV_EXCLUDE_NEWER"),
            Some(STUDIO_LOCK_EXCLUDE_NEWER)
        );

        let python = &steps[5];
        assert_eq!(
            python.program,
            "/w/studio/home/unsloth_studio/Scripts/python.exe"
        );
        assert_eq!(python.expect_stdout, Some("3.13"));

        let reinstall = &steps[6];
        assert_eq!(reinstall.program, POWERSHELL);
        assert_eq!(
            reinstall.args[4],
            uv_powershell(&[
                "pip",
                "install",
                "--python",
                "/w/studio/home/unsloth_studio/Scripts/python.exe",
                "--require-hashes",
                "--no-deps",
                "--reinstall",
                "-r",
                "/w/studio/home/flinttrade/studio-lock.txt",
            ])
        );
        let lock_file = reinstall.write_first.as_ref().expect("the lock");
        assert_eq!(lock_file.text, lock::WINDOWS_X86_64.text);

        let check = &steps[7];
        assert_eq!(
            check.args[4],
            uv_powershell(&[
                "pip",
                "freeze",
                "--python",
                "/w/studio/home/unsloth_studio/Scripts/python.exe",
            ])
        );
        assert_eq!(check.check_freeze, Some(&lock::WINDOWS_X86_64));
    }

    #[test]
    fn windows_training_still_pins_the_zoo_but_has_no_lock() {
        let steps = plan(Profile::Training)
            .steps(System::Windows, Arch::X86_64)
            .unwrap();
        let purposes: Vec<_> = steps.iter().map(|s| s.purpose).collect();
        assert_eq!(
            purposes,
            [
                Purpose::Fetch,
                Purpose::CheckOut,
                Purpose::Verify,
                Purpose::Install,
                Purpose::PinZoo,
            ]
        );
        assert!(has_env(&steps[3], "UV_OVERRIDE"));
        assert!(!has_env(&steps[3], "UV_EXCLUDE_NEWER"));
        assert!(!has_env(&steps[4], "UV_EXCLUDE_NEWER"));
    }

    #[test]
    fn a_folder_with_a_space_gets_no_override_but_still_the_pinned_zoo() {
        let plan = InstallPlan::in_workspace(Path::new("/Users/Asha Rao/ft"), Profile::ChatOnly);
        assert_eq!(plan.zoo_override(), None);
        let steps = plan.steps(System::Windows, Arch::X86_64).unwrap();
        assert!(!has_env(&steps[3], "UV_OVERRIDE"));
        assert!(steps[3].write_first.is_none());
        assert_eq!(steps[4].purpose, Purpose::PinZoo);
        assert!(
            steps[4].args[4]
                .contains("'/Users/Asha Rao/ft/studio/home/unsloth_studio/Scripts/python.exe'")
        );
    }

    #[test]
    fn windows_on_arm_and_relative_folders_are_refused() {
        for arch in [Arch::Aarch64, Arch::Other] {
            assert_eq!(
                plan(Profile::ChatOnly)
                    .steps(System::Windows, arch)
                    .unwrap_err(),
                PlanRefused::WindowsNotX86_64
            );
        }
        let relative = InstallPlan::in_workspace(Path::new("w"), Profile::ChatOnly);
        for system in [System::Linux, System::Windows] {
            assert_eq!(
                relative.steps(system, Arch::X86_64).unwrap_err(),
                PlanRefused::RelativeFolder
            );
        }
    }

    #[test]
    fn the_uv_script_prefers_the_installers_folder_then_path() {
        // Plain POSIX sh: the folders in the installer's own order, then PATH.
        let order = [
            "UV_INSTALL_DIR",
            "UV_UNMANAGED_INSTALL",
            "XDG_BIN_HOME",
            "XDG_DATA_HOME",
            "$HOME/.local/bin",
            "exec \"$d/uv\" \"$@\"",
            "exec uv \"$@\"",
        ];
        let mut at = 0;
        for word in order {
            let found = UV_SH[at..].find(word).unwrap_or_else(|| panic!("{word}"));
            at += found;
        }
        assert!(!UV_SH.contains("bash"));
    }

    #[test]
    fn the_windows_uv_script_looks_in_the_same_folders_then_winget_then_path() {
        let order = [
            "UV_INSTALL_DIR",
            "UV_UNMANAGED_INSTALL",
            "XDG_BIN_HOME",
            r"XDG_DATA_HOME '..\bin'",
            r"USERPROFILE '.local\bin'",
            r"LOCALAPPDATA 'Microsoft\WinGet\Links'",
            "$uv = 'uv'",
            "'uv.exe'",
        ];
        let mut at = 0;
        for word in order {
            let found = UV_PS[at..].find(word).unwrap_or_else(|| panic!("{word}"));
            at += found;
        }
        // Nothing the Windows command line would take apart.
        assert!(!UV_PS.contains('"'));
        let command = uv_powershell(&["pip", "freeze"]);
        assert!(command.starts_with(UV_PS));
        assert!(command.ends_with("& $uv 'pip' 'freeze'; exit $LASTEXITCODE"));
    }

    #[test]
    fn powershell_quoting_keeps_every_character_literal() {
        assert_eq!(powershell_quote("plain"), "'plain'");
        assert_eq!(
            powershell_quote(r"C:\Users\Asha Rao\$env:x"),
            r"'C:\Users\Asha Rao\$env:x'"
        );
        assert_eq!(powershell_quote("O'Neil"), "'O''Neil'");
        assert_eq!(powershell_quote("O\u{2019}Neil"), "'O\u{2019}\u{2019}Neil'");
        assert_eq!(powershell_quote(""), "''");
    }

    /// The lock, as `uv pip freeze` would print it after a good install.
    fn good_freeze(plan: &InstallPlan, lock: &Lock) -> String {
        let mut out = String::new();
        for (name, version) in lock::pins(lock.text).unwrap() {
            out.push_str(&format!("{name}=={version}\n"));
        }
        out.push_str(&format!("-e file://{}\n", plan.source.display()));
        out.push_str(&format!("{UNSLOTH_ZOO_REQUIREMENT}\n"));
        out.push_str(&format!(
            "diffusers @ git+https://github.com/huggingface/diffusers.git@{DIFFUSERS_MAIN_COMMIT}\n"
        ));
        out
    }

    struct Fake {
        head: &'static str,
        python: &'static str,
        fail_at: Option<Purpose>,
        freeze: String,
        ran: Vec<Purpose>,
    }

    impl Fake {
        fn new(head: &'static str) -> Self {
            Self::on(head, &lock::LINUX_X86_64)
        }

        fn on(head: &'static str, lock: &Lock) -> Self {
            Self {
                head,
                python: "3.13",
                fail_at: None,
                freeze: good_freeze(&plan(Profile::ChatOnly), lock),
                ran: Vec::new(),
            }
        }

        fn for_system(head: &'static str, system: System) -> Self {
            match system {
                System::Windows => Self::on(head, &lock::WINDOWS_X86_64),
                System::Linux | System::MacOs => Self::new(head),
            }
        }
    }

    impl Runner for Fake {
        fn run(&mut self, step: &Step) -> Result<StepOutput, String> {
            self.ran.push(step.purpose);
            Ok(StepOutput {
                success: self.fail_at != Some(step.purpose),
                stdout: match step.purpose {
                    Purpose::Verify => format!("{}\r\n", self.head),
                    Purpose::CheckPython => format!("{}\r\n", self.python),
                    Purpose::CheckLock => self.freeze.clone(),
                    _ => String::new(),
                },
            })
        }
    }

    #[test]
    fn the_installer_never_runs_on_another_commit() {
        for system in [System::Linux, System::Windows] {
            let mut fake = Fake::for_system("0000000000000000000000000000000000000000", system);
            let result = run(&plan(Profile::ChatOnly), system, Arch::X86_64, &mut fake);
            assert_eq!(
                result,
                Err(InstallFailed::WrongCommit {
                    found: "0000000000000000000000000000000000000000".to_owned()
                })
            );
            assert!(!fake.ran.contains(&Purpose::Install));
        }
    }

    #[test]
    fn another_python_than_the_locks_stops_before_the_reinstall() {
        for system in [System::Linux, System::Windows] {
            let mut fake = Fake::for_system(UNSLOTH_COMMIT, system);
            fake.python = "3.12";
            let result = run(&plan(Profile::ChatOnly), system, Arch::X86_64, &mut fake);
            assert_eq!(
                result,
                Err(InstallFailed::WrongPython {
                    found: "3.12".to_owned()
                })
            );
            assert!(!fake.ran.contains(&Purpose::HashInstall));
        }
    }

    #[test]
    fn a_failed_step_stops_the_install() {
        let mut fake = Fake::new(UNSLOTH_COMMIT);
        fake.fail_at = Some(Purpose::CheckOut);
        let result = run(
            &plan(Profile::ChatOnly),
            System::Linux,
            Arch::X86_64,
            &mut fake,
        );
        assert_eq!(result, Err(InstallFailed::StepFailed(Purpose::CheckOut)));
        assert_eq!(fake.ran, [Purpose::Fetch, Purpose::CheckOut]);

        for (system, count) in [(System::Linux, 7), (System::Windows, 8)] {
            let mut fine = Fake::for_system(UNSLOTH_COMMIT, system);
            assert_eq!(
                run(&plan(Profile::ChatOnly), system, Arch::X86_64, &mut fine),
                Ok(())
            );
            assert_eq!(fine.ran.len(), count, "{system:?}");
        }

        let mut reinstall = Fake::new(UNSLOTH_COMMIT);
        reinstall.fail_at = Some(Purpose::HashInstall);
        assert_eq!(
            run(
                &plan(Profile::ChatOnly),
                System::Linux,
                Arch::X86_64,
                &mut reinstall
            ),
            Err(InstallFailed::StepFailed(Purpose::HashInstall))
        );
        assert!(!reinstall.ran.contains(&Purpose::CheckLock));

        let mut zoo = Fake::for_system(UNSLOTH_COMMIT, System::Windows);
        zoo.fail_at = Some(Purpose::PinZoo);
        assert_eq!(
            run(
                &plan(Profile::ChatOnly),
                System::Windows,
                Arch::X86_64,
                &mut zoo
            ),
            Err(InstallFailed::StepFailed(Purpose::PinZoo))
        );
        assert!(!zoo.ran.contains(&Purpose::HashInstall));
    }

    #[test]
    fn an_environment_that_is_not_the_lock_fails_the_install() {
        let mut fake = Fake::new(UNSLOTH_COMMIT);
        fake.freeze = fake
            .freeze
            .replace("transformers==5.5.0", "transformers==5.16.1")
            + "torch==2.10.0\n";
        let result = run(
            &plan(Profile::ChatOnly),
            System::Linux,
            Arch::X86_64,
            &mut fake,
        );
        let Err(InstallFailed::LockMismatch(mismatch)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(mismatch.extra, ["torch"]);
        assert_eq!(
            mismatch.other_version,
            [(
                "transformers".to_owned(),
                "5.5.0".to_owned(),
                "5.16.1".to_owned()
            )]
        );
    }

    #[test]
    fn zoo_from_main_fails_the_windows_install() {
        let mut fake = Fake::for_system(UNSLOTH_COMMIT, System::Windows);
        fake.freeze = fake.freeze.replace(
            UNSLOTH_ZOO_REQUIREMENT,
            "unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo@1111111111111111111111111111111111111111",
        );
        let result = run(
            &plan(Profile::ChatOnly),
            System::Windows,
            Arch::X86_64,
            &mut fake,
        );
        assert!(
            matches!(result, Err(InstallFailed::LockMismatch(_))),
            "{result:?}"
        );
    }

    #[test]
    fn an_unlocked_install_has_no_check_to_fail() {
        let mut fake = Fake::new(UNSLOTH_COMMIT);
        fake.freeze = "anything==1\n".to_owned();
        fake.python = "3.11";
        assert_eq!(
            run(
                &plan(Profile::ChatOnly),
                System::Linux,
                Arch::Aarch64,
                &mut fake
            ),
            Ok(())
        );
        assert_eq!(fake.ran.len(), 4);
    }
}
