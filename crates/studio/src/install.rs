//! Installing the pinned Studio, as a list of steps.
//!
//! The install is data: [`InstallPlan::steps`] returns the commands, their
//! arguments, their environment and their folder, and whoever installs runs
//! them in order through a [`Runner`], stopping at the first that fails.
//! Building the plan touches nothing, so tests can check it exactly.
//!
//! The steps fetch Unsloth's source, check out [`UNSLOTH_COMMIT`], check
//! that the checkout really is that commit, and run that commit's own
//! `install.sh --local` from the checkout. The installer is told where to
//! install (`UNSLOTH_STUDIO_HOME`, inside FlintTrade's workspace, so it never
//! touches `~/.unsloth`), not to start Studio when it finishes
//! (`UNSLOTH_SKIP_AUTOSTART`), which unsloth-zoo commit to take
//! (`UNSLOTH_ZOO_REF`) and to keep its download cache inside that folder.
//!
//! Where FlintTrade has a hashed lock ([`crate::lock`]: the chat-only profile
//! on Linux x86-64 and on Apple Silicon), three things are added:
//!
//! 1. the installer runs with `UV_EXCLUDE_NEWER` set to the lock's date, so
//!    its own resolution lands on the lock's versions;
//! 2. FlintTrade then reinstalls every locked package with
//!    `uv pip install --require-hashes --no-deps --reinstall`, from a lock
//!    file the runner writes into Studio's home and with a uv cache of its
//!    own there, so every PyPI package is the locked bytes;
//! 3. `uv pip freeze` is compared with the lock ([`crate::lock::check_freeze`]),
//!    and any package missing, extra or at another version stops the install.
//!
//! Elsewhere (the training profile, Linux on Arm, Intel Macs) there is no
//! lock yet, and the plan is the installer alone, exactly as before:
//! [`InstallPlan::hash_check`] says so, and the desk shows it.
//!
//! Both FlintTrade steps run uv the way the installer finds it: the pinned
//! installer uses a `uv` already on `PATH` when it is new enough, and
//! otherwise downloads its pinned uv (checking its SHA-256) into
//! `UV_INSTALL_DIR`, `UV_UNMANAGED_INSTALL`, `XDG_BIN_HOME`,
//! `$XDG_DATA_HOME/../bin` or `~/.local/bin`, the first that is set. Studio's
//! own environment holds no uv. So the steps take `uv` from that folder when
//! it is there, and from `PATH` otherwise ([`UV_SH`]).
//!
//! Only Linux and macOS for now. The pinned Windows installer always takes
//! unsloth-zoo from its main branch, so it cannot be pinned this way, and
//! there is no Windows lock.

use std::path::{Path, PathBuf};

use crate::lock::{self, FreezeMismatch, Lock};
use crate::pin::{STUDIO_LOCK_EXCLUDE_NEWER, UNSLOTH_COMMIT, UNSLOTH_REPO, UNSLOTH_ZOO_COMMIT};

/// The shell script both lock steps run uv through: the uv the pinned
/// installer downloads, from the folder it downloads it to, else the `uv` on
/// `PATH`, which is the one the installer used. Its arguments are uv's.
pub const UV_SH: &str = r#"d="${UV_INSTALL_DIR:-${UV_UNMANAGED_INSTALL:-${XDG_BIN_HOME:-}}}"
if [ -z "$d" ] && [ -n "${XDG_DATA_HOME:-}" ]; then d="$XDG_DATA_HOME/../bin"; fi
if [ -z "$d" ] && [ -n "${HOME:-}" ]; then d="$HOME/.local/bin"; fi
if [ -n "$d" ] && [ -x "$d/uv" ]; then exec "$d/uv" "$@"; fi
exec uv "$@""#;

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
    /// Windows).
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
/// chat-only profile on Linux x86-64 and on macOS on Apple Silicon for now.
#[must_use]
pub fn hash_check(profile: Profile, system: System, arch: Arch) -> HashCheck {
    if profile == Profile::Training {
        return HashCheck::NotLocked(NotLocked::Training);
    }
    match (system, arch) {
        (System::Linux, Arch::X86_64) => HashCheck::Locked(&lock::LINUX_X86_64),
        (System::MacOs, Arch::Aarch64) => HashCheck::Locked(&lock::MACOS_ARM64),
        _ => HashCheck::NotLocked(NotLocked::Platform),
    }
}

/// Why no plan was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanRefused {
    /// The pinned Windows installer takes unsloth-zoo from its main branch.
    WindowsNotPinnable,
    /// A folder was not absolute.
    RelativeFolder,
}

/// One command of the install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What the step is for, for the progress list.
    pub purpose: Purpose,
    /// The program, found on `PATH`.
    pub program: &'static str,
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
    /// Studio's home: its virtual environment, `bin/unsloth`, its settings,
    /// keys and models.
    pub home: PathBuf,
    /// What the install includes.
    pub profile: Profile,
}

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
    /// it (`$UNSLOTH_STUDIO_HOME/unsloth_studio`).
    #[must_use]
    pub fn venv_python(&self) -> PathBuf {
        self.home.join("unsloth_studio").join("bin").join("python")
    }

    /// Where the runner writes the lock for the hashed reinstall.
    #[must_use]
    pub fn lock_file(&self) -> PathBuf {
        self.home.join("flinttrade").join("studio-lock.txt")
    }

    /// The uv cache of the hashed reinstall, apart from the installer's, so
    /// every locked file is fetched again and checked.
    #[must_use]
    pub fn lock_cache(&self) -> PathBuf {
        self.home.join("flinttrade").join("uv-cache")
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
    /// [`PlanRefused`] on Windows, or when a folder is not absolute.
    pub fn steps(&self, system: System, arch: Arch) -> Result<Vec<Step>, PlanRefused> {
        if system == System::Windows {
            return Err(PlanRefused::WindowsNotPinnable);
        }
        if !self.source.is_absolute() || !self.home.is_absolute() {
            return Err(PlanRefused::RelativeFolder);
        }
        let parent = self.source.parent().unwrap_or(&self.source).to_path_buf();
        let source = self.source.to_string_lossy().into_owned();
        let mut install_args = vec![
            "./install.sh".to_owned(),
            "--local".to_owned(),
            "--isolated-uv-cache".to_owned(),
        ];
        if self.profile == Profile::ChatOnly {
            install_args.push("--no-torch".to_owned());
        }
        let locked = match self.hash_check(system, arch) {
            HashCheck::Locked(lock) => Some(lock),
            HashCheck::NotLocked(_) => None,
        };
        let mut install_env = vec![
            (
                "UNSLOTH_STUDIO_HOME",
                self.home.to_string_lossy().into_owned(),
            ),
            ("UNSLOTH_SKIP_AUTOSTART", "1".to_owned()),
            ("UNSLOTH_ZOO_REF", UNSLOTH_ZOO_COMMIT.to_owned()),
        ];
        if locked.is_some() {
            install_env.push(("UV_EXCLUDE_NEWER", STUDIO_LOCK_EXCLUDE_NEWER.to_owned()));
        }
        let mut steps = vec![
            Step {
                purpose: Purpose::Fetch,
                program: "git",
                args: vec![
                    "clone".to_owned(),
                    "--filter=blob:none".to_owned(),
                    "--no-checkout".to_owned(),
                    UNSLOTH_REPO.to_owned(),
                    source.clone(),
                ],
                env: Vec::new(),
                cwd: parent,
                expect_stdout: None,
                check_freeze: None,
                write_first: None,
            },
            Step {
                purpose: Purpose::CheckOut,
                program: "git",
                args: vec![
                    "-C".to_owned(),
                    source.clone(),
                    "checkout".to_owned(),
                    "--detach".to_owned(),
                    UNSLOTH_COMMIT.to_owned(),
                ],
                env: Vec::new(),
                cwd: self.source.clone(),
                expect_stdout: None,
                check_freeze: None,
                write_first: None,
            },
            Step {
                purpose: Purpose::Verify,
                program: "git",
                args: vec![
                    "-C".to_owned(),
                    source,
                    "rev-parse".to_owned(),
                    "HEAD".to_owned(),
                ],
                env: Vec::new(),
                cwd: self.source.clone(),
                expect_stdout: Some(UNSLOTH_COMMIT),
                check_freeze: None,
                write_first: None,
            },
            Step {
                purpose: Purpose::Install,
                program: "sh",
                args: install_args,
                env: install_env,
                cwd: self.source.clone(),
                expect_stdout: None,
                check_freeze: None,
                write_first: None,
            },
        ];
        if let Some(lock) = locked {
            steps.extend(self.lock_steps(lock));
        }
        Ok(steps)
    }

    /// The hashed reinstall and the check after it.
    fn lock_steps(&self, lock: &'static Lock) -> [Step; 2] {
        let python = self.venv_python().to_string_lossy().into_owned();
        let uv = |args: &[&str]| -> Vec<String> {
            let mut all = vec![
                "-c".to_owned(),
                UV_SH.to_owned(),
                "flinttrade-uv".to_owned(),
            ];
            all.extend(args.iter().map(|a| (*a).to_owned()));
            all
        };
        let lock_file = self.lock_file().to_string_lossy().into_owned();
        let cache = (
            "UV_CACHE_DIR",
            self.lock_cache().to_string_lossy().into_owned(),
        );
        [
            Step {
                purpose: Purpose::HashInstall,
                program: "sh",
                args: uv(&[
                    "pip",
                    "install",
                    "--python",
                    &python,
                    "--require-hashes",
                    "--no-deps",
                    "--reinstall",
                    "-r",
                    &lock_file,
                ]),
                env: vec![cache.clone()],
                cwd: self.home.clone(),
                expect_stdout: None,
                check_freeze: None,
                write_first: Some(StepFile {
                    path: self.lock_file(),
                    text: lock.text,
                }),
            },
            Step {
                purpose: Purpose::CheckLock,
                program: "sh",
                args: uv(&["pip", "freeze", "--python", &python]),
                env: vec![cache],
                cwd: self.home.clone(),
                expect_stdout: None,
                check_freeze: Some(lock),
                write_first: None,
            },
        ]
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
                return Err(InstallFailed::WrongCommit {
                    found: found.to_owned(),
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
                Purpose::HashInstall,
                Purpose::CheckLock,
            ]
        );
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
            assert!(
                install.env.contains(&(wanted.0, wanted.1.to_owned())),
                "{wanted:?}"
            );
        }
        assert!(install.write_first.is_none() && install.check_freeze.is_none());
    }

    #[test]
    fn a_locked_install_reinstalls_the_lock_with_hashes_then_checks_it() {
        let plan = plan(Profile::ChatOnly);
        let steps = plan.steps(System::Linux, Arch::X86_64).unwrap();
        let reinstall = &steps[4];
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

        let check = &steps[5];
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
        assert_eq!(mac[5].check_freeze, Some(&lock::MACOS_ARM64));
    }

    #[test]
    fn only_the_chat_profile_on_linux_x86_and_apple_silicon_is_locked() {
        let chat = plan(Profile::ChatOnly);
        assert_eq!(
            chat.hash_check(System::Linux, Arch::X86_64),
            HashCheck::Locked(&lock::LINUX_X86_64)
        );
        assert_eq!(
            chat.hash_check(System::MacOs, Arch::Aarch64),
            HashCheck::Locked(&lock::MACOS_ARM64)
        );
        for (system, arch) in [
            (System::Linux, Arch::Aarch64),
            (System::MacOs, Arch::X86_64),
            (System::Linux, Arch::Other),
            (System::Windows, Arch::X86_64),
        ] {
            assert_eq!(
                chat.hash_check(system, arch),
                HashCheck::NotLocked(NotLocked::Platform),
                "{system:?} {arch:?}"
            );
        }
        assert_eq!(
            plan(Profile::Training).hash_check(System::Linux, Arch::X86_64),
            HashCheck::NotLocked(NotLocked::Training)
        );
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
        let steps = plan(Profile::Training)
            .steps(System::MacOs, Arch::Aarch64)
            .unwrap();
        assert!(!steps[3].args.iter().any(|a| a == "--no-torch"));
    }

    #[test]
    fn windows_and_relative_folders_are_refused() {
        assert_eq!(
            plan(Profile::ChatOnly)
                .steps(System::Windows, Arch::X86_64)
                .unwrap_err(),
            PlanRefused::WindowsNotPinnable
        );
        let relative = InstallPlan::in_workspace(Path::new("w"), Profile::ChatOnly);
        assert_eq!(
            relative.steps(System::Linux, Arch::X86_64).unwrap_err(),
            PlanRefused::RelativeFolder
        );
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

    /// The lock, as `uv pip freeze` would print it after a good install.
    fn good_freeze(plan: &InstallPlan) -> String {
        let mut out = String::new();
        for (name, version) in lock::pins(lock::LINUX_X86_64.text).unwrap() {
            out.push_str(&format!("{name}=={version}\n"));
        }
        out.push_str(&format!("-e file://{}\n", plan.source.display()));
        out.push_str(&format!(
            "unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo@{UNSLOTH_ZOO_COMMIT}\n"
        ));
        out.push_str(&format!(
            "diffusers @ git+https://github.com/huggingface/diffusers.git@{DIFFUSERS_MAIN_COMMIT}\n"
        ));
        out
    }

    struct Fake {
        head: &'static str,
        fail_at: Option<Purpose>,
        freeze: String,
        ran: Vec<Purpose>,
    }

    impl Fake {
        fn new(head: &'static str) -> Self {
            Self {
                head,
                fail_at: None,
                freeze: good_freeze(&plan(Profile::ChatOnly)),
                ran: Vec::new(),
            }
        }
    }

    impl Runner for Fake {
        fn run(&mut self, step: &Step) -> Result<StepOutput, String> {
            self.ran.push(step.purpose);
            Ok(StepOutput {
                success: self.fail_at != Some(step.purpose),
                stdout: match step.purpose {
                    Purpose::Verify => format!("{}\n", self.head),
                    Purpose::CheckLock => self.freeze.clone(),
                    _ => String::new(),
                },
            })
        }
    }

    #[test]
    fn the_installer_never_runs_on_another_commit() {
        let mut fake = Fake::new("0000000000000000000000000000000000000000");
        let result = run(
            &plan(Profile::ChatOnly),
            System::Linux,
            Arch::X86_64,
            &mut fake,
        );
        assert_eq!(
            result,
            Err(InstallFailed::WrongCommit {
                found: "0000000000000000000000000000000000000000".to_owned()
            })
        );
        assert!(!fake.ran.contains(&Purpose::Install));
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

        let mut fine = Fake::new(UNSLOTH_COMMIT);
        assert_eq!(
            run(
                &plan(Profile::ChatOnly),
                System::Linux,
                Arch::X86_64,
                &mut fine
            ),
            Ok(())
        );
        assert_eq!(fine.ran.len(), 6);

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
    fn an_unlocked_install_has_no_check_to_fail() {
        let mut fake = Fake::new(UNSLOTH_COMMIT);
        fake.freeze = "anything==1\n".to_owned();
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
