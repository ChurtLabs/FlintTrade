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
//! Only Linux and macOS for now. The pinned Windows installer always takes
//! unsloth-zoo from its main branch, so it cannot be pinned this way; Windows
//! waits for FlintTrade's hashed lock, which also replaces the
//! zoo reference on the other two.

use std::path::{Path, PathBuf};

use crate::pin::{UNSLOTH_COMMIT, UNSLOTH_REPO, UNSLOTH_ZOO_COMMIT};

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

    /// The steps, in order.
    ///
    /// # Errors
    ///
    /// [`PlanRefused`] on Windows, or when a folder is not absolute.
    pub fn steps(&self, system: System) -> Result<Vec<Step>, PlanRefused> {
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
        Ok(vec![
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
            },
            Step {
                purpose: Purpose::Install,
                program: "sh",
                args: install_args,
                env: vec![
                    (
                        "UNSLOTH_STUDIO_HOME",
                        self.home.to_string_lossy().into_owned(),
                    ),
                    ("UNSLOTH_SKIP_AUTOSTART", "1".to_owned()),
                    ("UNSLOTH_ZOO_REF", UNSLOTH_ZOO_COMMIT.to_owned()),
                ],
                cwd: self.source.clone(),
                expect_stdout: None,
            },
        ])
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
    /// Runs `step` and waits for it.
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
}

/// Runs every step in order, stopping at the first that fails.
///
/// # Errors
///
/// [`InstallFailed`] with the step that stopped the install.
pub fn run(
    plan: &InstallPlan,
    system: System,
    runner: &mut dyn Runner,
) -> Result<(), InstallFailed> {
    let steps = plan.steps(system).map_err(InstallFailed::Refused)?;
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
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(profile: Profile) -> InstallPlan {
        InstallPlan::in_workspace(Path::new("/w"), profile)
    }

    #[test]
    fn the_install_runs_the_pinned_installer_with_the_pinned_zoo() {
        let steps = plan(Profile::ChatOnly).steps(System::Linux).unwrap();
        let purposes: Vec<_> = steps.iter().map(|s| s.purpose).collect();
        assert_eq!(
            purposes,
            [
                Purpose::Fetch,
                Purpose::CheckOut,
                Purpose::Verify,
                Purpose::Install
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
        assert!(
            install
                .env
                .contains(&("UNSLOTH_ZOO_REF", UNSLOTH_ZOO_COMMIT.to_owned()))
        );
        assert!(
            install
                .env
                .contains(&("UNSLOTH_STUDIO_HOME", "/w/studio/home".to_owned()))
        );
        assert!(
            install
                .env
                .contains(&("UNSLOTH_SKIP_AUTOSTART", "1".to_owned()))
        );
    }

    #[test]
    fn a_training_install_keeps_pytorch() {
        let steps = plan(Profile::Training).steps(System::MacOs).unwrap();
        assert!(!steps[3].args.iter().any(|a| a == "--no-torch"));
    }

    #[test]
    fn windows_and_relative_folders_are_refused() {
        assert_eq!(
            plan(Profile::ChatOnly).steps(System::Windows).unwrap_err(),
            PlanRefused::WindowsNotPinnable
        );
        let relative = InstallPlan::in_workspace(Path::new("w"), Profile::ChatOnly);
        assert_eq!(
            relative.steps(System::Linux).unwrap_err(),
            PlanRefused::RelativeFolder
        );
    }

    struct Fake {
        head: &'static str,
        fail_at: Option<Purpose>,
        ran: Vec<Purpose>,
    }

    impl Runner for Fake {
        fn run(&mut self, step: &Step) -> Result<StepOutput, String> {
            self.ran.push(step.purpose);
            Ok(StepOutput {
                success: self.fail_at != Some(step.purpose),
                stdout: if step.purpose == Purpose::Verify {
                    format!("{}\n", self.head)
                } else {
                    String::new()
                },
            })
        }
    }

    #[test]
    fn the_installer_never_runs_on_another_commit() {
        let mut fake = Fake {
            head: "0000000000000000000000000000000000000000",
            fail_at: None,
            ran: Vec::new(),
        };
        let result = run(&plan(Profile::ChatOnly), System::Linux, &mut fake);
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
        let mut fake = Fake {
            head: UNSLOTH_COMMIT,
            fail_at: Some(Purpose::CheckOut),
            ran: Vec::new(),
        };
        let result = run(&plan(Profile::ChatOnly), System::Linux, &mut fake);
        assert_eq!(result, Err(InstallFailed::StepFailed(Purpose::CheckOut)));
        assert_eq!(fake.ran, [Purpose::Fetch, Purpose::CheckOut]);

        let mut fine = Fake {
            head: UNSLOTH_COMMIT,
            fail_at: None,
            ran: Vec::new(),
        };
        assert_eq!(
            run(&plan(Profile::ChatOnly), System::Linux, &mut fine),
            Ok(())
        );
        assert_eq!(fine.ran.len(), 4);
    }
}
