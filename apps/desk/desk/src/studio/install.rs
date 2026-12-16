//! Installing the pinned Studio: the steps the Studio crate plans, run as
//! processes, with their output appended to `studio/install.log` in the
//! workspace. Never the desk's own log, and nothing secret passes through.

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use flinttrade_studio::install::{
    self, InstallFailed, InstallPlan, PlanRefused, Purpose, Runner, Step, StepOutput, System,
};
use flinttrade_view::studio::{InstallFault, Step as ViewStep};

use super::process::open_log;

/// This computer's system, as the plan takes it.
pub const fn this_system() -> System {
    if cfg!(target_os = "windows") {
        System::Windows
    } else if cfg!(target_os = "macos") {
        System::MacOs
    } else {
        System::Linux
    }
}

/// The step as the view words it.
pub const fn view_step(purpose: Purpose) -> ViewStep {
    match purpose {
        Purpose::Fetch => ViewStep::Fetch,
        Purpose::CheckOut => ViewStep::CheckOut,
        Purpose::Verify => ViewStep::Verify,
        Purpose::Install => ViewStep::Install,
    }
}

/// Why an install stopped, as the view words it.
pub fn view_fault(failed: &InstallFailed) -> InstallFault {
    match failed {
        InstallFailed::Refused(PlanRefused::WindowsNotPinnable) => InstallFault::Windows,
        InstallFailed::Refused(PlanRefused::RelativeFolder) => InstallFault::Folder,
        InstallFailed::CouldNotStart { purpose, .. } => {
            InstallFault::CouldNotStart(view_step(*purpose))
        }
        InstallFailed::StepFailed(purpose) => InstallFault::StepFailed(view_step(*purpose)),
        InstallFailed::WrongCommit { .. } => InstallFault::WrongCommit,
    }
}

/// The step that runs now, shared with the window.
pub type Current = Arc<Mutex<Option<Purpose>>>;

/// Runs one step and waits for it.
pub trait Exec {
    /// Runs `step` with its output appended to the log; `capture` returns
    /// its standard output instead (it is still written to the log).
    ///
    /// # Errors
    ///
    /// A text saying why the program could not be started.
    fn exec(&mut self, step: &Step, capture: bool) -> Result<StepOutput, String>;

    /// Writes one line of the desk's own to the log.
    fn note(&mut self, line: &str);
}

/// The runner the plan is given: it shows which step runs, skips fetching
/// a source that is already there, and hands each step to an [`Exec`].
pub struct DeskRunner<E: Exec> {
    exec: E,
    current: Current,
    source_present: bool,
}

impl<E: Exec> DeskRunner<E> {
    /// A runner for a plan whose source is already checked out when
    /// `source_present`.
    pub const fn new(exec: E, current: Current, source_present: bool) -> Self {
        Self {
            exec,
            current,
            source_present,
        }
    }
}

impl<E: Exec> Runner for DeskRunner<E> {
    fn run(&mut self, step: &Step) -> Result<StepOutput, String> {
        if let Ok(mut current) = self.current.lock() {
            *current = Some(step.purpose);
        }
        if step.purpose == Purpose::Fetch && self.source_present {
            // `git clone` refuses a folder that is there; checking out the
            // pinned commit and checking it again is what matters.
            self.exec
                .note("Unsloth's source is already here: not downloading it again.");
            return Ok(StepOutput {
                success: true,
                stdout: String::new(),
            });
        }
        self.exec
            .note(&format!("{} {}", step.program, step.args.join(" ")));
        self.exec.exec(step, step.expect_stdout.is_some())
    }
}

/// Runs each step as a process, appending to the install log.
pub struct ProcessExec {
    log: PathBuf,
}

impl ProcessExec {
    /// Appends to `log`.
    pub const fn new(log: PathBuf) -> Self {
        Self { log }
    }

    fn file(&self) -> Result<File, String> {
        open_log(&self.log).map_err(|e| format!("the install log: {e}"))
    }
}

impl Exec for ProcessExec {
    fn exec(&mut self, step: &Step, capture: bool) -> Result<StepOutput, String> {
        std::fs::create_dir_all(&step.cwd).map_err(|e| e.to_string())?;
        let out = self.file()?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(step.program);
        cmd.args(&step.args)
            .envs(step.env.iter().map(|(k, v)| (*k, v.as_str())))
            .current_dir(&step.cwd)
            .stdin(Stdio::null())
            .stderr(Stdio::from(err));
        if capture {
            cmd.stdout(Stdio::piped());
        } else {
            cmd.stdout(Stdio::from(out));
        }
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let mut stdout = String::new();
        if let Some(mut pipe) = child.stdout.take() {
            let _ = pipe.read_to_string(&mut stdout);
            if let Ok(mut log) = self.file() {
                let _ = log.write_all(stdout.as_bytes());
            }
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        Ok(StepOutput {
            success: status.success(),
            stdout,
        })
    }

    fn note(&mut self, line: &str) {
        if let Ok(mut log) = self.file() {
            let _ = writeln!(log, "== {line}");
        }
    }
}

/// Installs the pinned Studio by `plan`. Blocks; run it on the background
/// executor.
pub fn install(
    plan: &InstallPlan,
    system: System,
    exec: impl Exec,
    current: Current,
) -> Result<(), InstallFailed> {
    let present = plan.source.join(".git").exists();
    let mut runner = DeskRunner::new(exec, current.clone(), present);
    let result = install::run(plan, system, &mut runner);
    if let Ok(mut current) = current.lock() {
        *current = None;
    }
    result
}

/// Whether the Studio in `home` is installed: its own `unsloth` is there.
pub fn installed(home: &Path) -> bool {
    home.join("bin").join("unsloth").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_studio::install::Profile;
    use flinttrade_studio::pin::UNSLOTH_COMMIT;

    #[derive(Default)]
    struct Fake {
        ran: Vec<Purpose>,
        notes: Vec<String>,
        fail: Option<Purpose>,
        head: &'static str,
    }

    impl Exec for &mut Fake {
        fn exec(&mut self, step: &Step, capture: bool) -> Result<StepOutput, String> {
            self.ran.push(step.purpose);
            assert_eq!(capture, step.purpose == Purpose::Verify);
            Ok(StepOutput {
                success: self.fail != Some(step.purpose),
                stdout: if capture {
                    format!("{}\n", self.head)
                } else {
                    String::new()
                },
            })
        }

        fn note(&mut self, line: &str) {
            self.notes.push(line.to_owned());
        }
    }

    fn plan() -> InstallPlan {
        InstallPlan::in_workspace(Path::new("/nowhere/flinttrade"), Profile::ChatOnly)
    }

    #[test]
    fn a_fresh_install_runs_every_step_and_clears_the_step_shown() {
        let mut fake = Fake {
            head: UNSLOTH_COMMIT,
            ..Fake::default()
        };
        let current: Current = Arc::default();
        install(&plan(), System::Linux, &mut fake, current.clone()).expect("install");
        assert_eq!(
            fake.ran,
            [
                Purpose::Fetch,
                Purpose::CheckOut,
                Purpose::Verify,
                Purpose::Install
            ]
        );
        assert!(fake.notes.iter().any(|n| n.starts_with("sh ./install.sh")));
        assert_eq!(*current.lock().expect("lock"), None);
    }

    #[test]
    fn a_source_already_there_is_not_fetched_again() {
        let mut fake = Fake {
            head: UNSLOTH_COMMIT,
            ..Fake::default()
        };
        let current: Current = Arc::default();
        let mut runner = DeskRunner::new(&mut fake, current, true);
        install::run(&plan(), System::Linux, &mut runner).expect("install");
        assert_eq!(fake.ran[0], Purpose::CheckOut);
        assert!(fake.notes[0].contains("already here"));
    }

    #[test]
    fn failures_say_which_step() {
        let mut fake = Fake {
            head: UNSLOTH_COMMIT,
            fail: Some(Purpose::Install),
            ..Fake::default()
        };
        let failed = install(&plan(), System::Linux, &mut fake, Arc::default()).unwrap_err();
        assert_eq!(
            view_fault(&failed),
            InstallFault::StepFailed(flinttrade_view::studio::Step::Install)
        );

        let mut other = Fake {
            head: "0000000",
            ..Fake::default()
        };
        let failed = install(&plan(), System::MacOs, &mut other, Arc::default()).unwrap_err();
        assert_eq!(view_fault(&failed), InstallFault::WrongCommit);
        // It stopped before the installer ran.
        assert!(!other.ran.contains(&Purpose::Install));
    }

    #[test]
    fn windows_is_refused_before_anything_runs() {
        let mut fake = Fake::default();
        let failed = install(&plan(), System::Windows, &mut fake, Arc::default()).unwrap_err();
        assert_eq!(view_fault(&failed), InstallFault::Windows);
        assert!(fake.ran.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_process_runner_appends_to_the_log_and_captures_only_when_asked() {
        let dir =
            std::env::temp_dir().join(format!("flinttrade-studio-inst-{}", std::process::id()));
        let log = dir.join("install.log");
        let mut exec = ProcessExec::new(log.clone());
        let step = |args: &[&str], expect: Option<&'static str>| Step {
            purpose: Purpose::Verify,
            program: "sh",
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            env: vec![("FLINTTRADE_TEST", "x".to_owned())],
            cwd: dir.clone(),
            expect_stdout: expect,
        };
        let plain = exec
            .exec(&step(&["-c", "echo plain; echo err >&2"], None), false)
            .expect("run");
        assert!(plain.success && plain.stdout.is_empty());
        let caught = exec
            .exec(&step(&["-c", "echo $FLINTTRADE_TEST"], Some("x")), true)
            .expect("run");
        assert_eq!(caught.stdout.trim(), "x");
        let failed = exec
            .exec(&step(&["-c", "exit 3"], None), false)
            .expect("run");
        assert!(!failed.success);
        exec.note("done");
        let text = std::fs::read_to_string(&log).expect("log");
        for line in ["plain", "err", "x", "== done"] {
            assert!(text.contains(line), "{line}: {text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
