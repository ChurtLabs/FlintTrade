//! Installing the pinned Studio: the steps the Studio crate plans, run as
//! processes, with their output appended to `studio/install.log` in the
//! workspace. Never the desk's own log, and nothing secret passes through.

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use flinttrade_studio::install::{
    self, Arch, HashCheck, InstallFailed, InstallPlan, NotLocked, PlanRefused, Purpose, Runner,
    Step, StepOutput, System,
};
use flinttrade_studio::launch;
use flinttrade_view::studio::{InstallFault, Packages, Step as ViewStep};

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

/// This computer's processor, as the plan takes it.
pub const fn this_arch() -> Arch {
    if cfg!(target_arch = "x86_64") {
        Arch::X86_64
    } else if cfg!(target_arch = "aarch64") {
        Arch::Aarch64
    } else {
        Arch::Other
    }
}

/// The step as the view words it.
pub const fn view_step(purpose: Purpose) -> ViewStep {
    match purpose {
        Purpose::Fetch => ViewStep::Fetch,
        Purpose::CheckOut => ViewStep::CheckOut,
        Purpose::Verify => ViewStep::Verify,
        Purpose::Install => ViewStep::Install,
        Purpose::PinZoo => ViewStep::PinZoo,
        Purpose::CheckPython => ViewStep::CheckPython,
        Purpose::HashInstall => ViewStep::HashInstall,
        Purpose::CheckLock => ViewStep::CheckLock,
    }
}

/// Whether the plan's packages are hash-checked, as the view words it.
pub const fn view_packages(check: HashCheck) -> Packages {
    match check {
        HashCheck::Locked(_) => Packages::HashChecked,
        HashCheck::NotLocked(NotLocked::Training) => Packages::TrainingNotLocked,
        HashCheck::NotLocked(NotLocked::Platform) => Packages::PlatformNotLocked,
    }
}

/// Why an install stopped, as the view words it.
pub fn view_fault(failed: &InstallFailed) -> InstallFault {
    match failed {
        InstallFailed::Refused(PlanRefused::WindowsNotX86_64) => InstallFault::WindowsNotX86_64,
        InstallFailed::Refused(PlanRefused::RelativeFolder) => InstallFault::Folder,
        InstallFailed::CouldNotStart { purpose, .. } => {
            InstallFault::CouldNotStart(view_step(*purpose))
        }
        InstallFailed::StepFailed(purpose) => InstallFault::StepFailed(view_step(*purpose)),
        InstallFailed::WrongCommit { .. } => InstallFault::WrongCommit,
        InstallFailed::WrongPython { .. } => InstallFault::WrongPython,
        InstallFailed::LockMismatch(_) => InstallFault::LockMismatch,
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
        self.exec.exec(step, step.captures_stdout())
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
        if let Some(file) = &step.write_first {
            if let Some(folder) = file.path.parent() {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
            std::fs::write(&file.path, file.text)
                .map_err(|e| format!("{}: {e}", file.path.display()))?;
        }
        let out = self.file()?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&step.program);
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
        let mut bytes = Vec::new();
        if let Some(mut pipe) = child.stdout.take() {
            let _ = pipe.read_to_end(&mut bytes);
            if let Ok(mut log) = self.file() {
                let _ = log.write_all(&bytes);
            }
        }
        // Text that is not UTF-8 (a Windows code page) is kept, marked, so
        // a check that reads it fails rather than reading half of it.
        let stdout = String::from_utf8_lossy(&bytes).into_owned();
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
    arch: Arch,
    exec: impl Exec,
    current: Current,
) -> Result<(), InstallFailed> {
    let present = plan.source.join(".git").exists();
    let mut runner = DeskRunner::new(exec, current.clone(), present);
    let result = install::run(plan, system, arch, &mut runner);
    if let Err(InstallFailed::LockMismatch(mismatch)) = &result {
        // What differs goes to the install log, where the tab points.
        runner.exec.note(&format!(
            "the installed packages differ from FlintTrade's lock: {mismatch}"
        ));
    }
    if let Ok(mut current) = current.lock() {
        *current = None;
    }
    result
}

/// Whether the Studio in `home` is installed: its own launcher is there,
/// and on Windows its environment's Python too.
pub fn installed(home: &Path) -> bool {
    launch::install_finished(home, this_system(), Path::is_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_studio::install::Profile;
    use flinttrade_studio::lock;
    use flinttrade_studio::pin::{DIFFUSERS_MAIN_COMMIT, UNSLOTH_COMMIT, UNSLOTH_ZOO_COMMIT};

    #[derive(Default)]
    struct Fake {
        ran: Vec<Purpose>,
        notes: Vec<String>,
        fail: Option<Purpose>,
        head: &'static str,
        freeze: Option<String>,
    }

    /// What `uv pip freeze` prints after a good install from `plan()`.
    fn good_freeze() -> String {
        freeze_of(&lock::LINUX_X86_64)
    }

    fn freeze_of(lock: &lock::Lock) -> String {
        let mut out = String::new();
        for (name, version) in lock::pins(lock.text).expect("lock") {
            out.push_str(&format!("{name}=={version}\n"));
        }
        out.push_str("-e file:///nowhere/flinttrade/studio/src\n");
        out.push_str(&format!(
            "unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo@{UNSLOTH_ZOO_COMMIT}\n\
             diffusers @ git+https://github.com/huggingface/diffusers.git@{DIFFUSERS_MAIN_COMMIT}\n"
        ));
        out
    }

    impl Exec for &mut Fake {
        fn exec(&mut self, step: &Step, capture: bool) -> Result<StepOutput, String> {
            self.ran.push(step.purpose);
            assert_eq!(
                capture,
                matches!(
                    step.purpose,
                    Purpose::Verify | Purpose::CheckPython | Purpose::CheckLock
                )
            );
            Ok(StepOutput {
                success: self.fail != Some(step.purpose),
                stdout: match step.purpose {
                    Purpose::Verify => format!("{}\n", self.head),
                    Purpose::CheckPython => "3.13\n".to_owned(),
                    Purpose::CheckLock => self.freeze.clone().unwrap_or_else(good_freeze),
                    _ => String::new(),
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
        install(
            &plan(),
            System::Linux,
            Arch::X86_64,
            &mut fake,
            current.clone(),
        )
        .expect("install");
        assert_eq!(
            fake.ran,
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
        install::run(&plan(), System::Linux, Arch::X86_64, &mut runner).expect("install");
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
        let failed = install(
            &plan(),
            System::Linux,
            Arch::X86_64,
            &mut fake,
            Arc::default(),
        )
        .unwrap_err();
        assert_eq!(
            view_fault(&failed),
            InstallFault::StepFailed(flinttrade_view::studio::Step::Install)
        );

        let mut other = Fake {
            head: "0000000",
            ..Fake::default()
        };
        let failed = install(
            &plan(),
            System::MacOs,
            Arch::Aarch64,
            &mut other,
            Arc::default(),
        )
        .unwrap_err();
        assert_eq!(view_fault(&failed), InstallFault::WrongCommit);
        // It stopped before the installer ran.
        assert!(!other.ran.contains(&Purpose::Install));
    }

    #[test]
    fn windows_on_arm_is_refused_before_anything_runs() {
        let mut fake = Fake::default();
        let failed = install(
            &plan(),
            System::Windows,
            Arch::Aarch64,
            &mut fake,
            Arc::default(),
        )
        .unwrap_err();
        assert_eq!(view_fault(&failed), InstallFault::WindowsNotX86_64);
        assert!(fake.ran.is_empty());
    }

    #[test]
    fn windows_x86_runs_the_powershell_installer_then_the_pinned_zoo() {
        let mut fake = Fake {
            head: UNSLOTH_COMMIT,
            freeze: Some(freeze_of(&lock::WINDOWS_X86_64)),
            ..Fake::default()
        };
        install(
            &plan(),
            System::Windows,
            Arch::X86_64,
            &mut fake,
            Arc::default(),
        )
        .expect("install");
        assert_eq!(
            fake.ran,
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
        assert!(fake.notes.iter().any(|n| n.starts_with(
            "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File"
        )));
        assert_eq!(view_step(Purpose::PinZoo), ViewStep::PinZoo);
        assert_eq!(
            view_fault(&InstallFailed::WrongPython {
                found: "3.12".to_owned()
            }),
            InstallFault::WrongPython
        );
    }

    #[test]
    fn a_lock_mismatch_stops_the_install_and_says_why_in_the_log() {
        let mut fake = Fake {
            head: UNSLOTH_COMMIT,
            freeze: Some(good_freeze().replace("transformers==5.5.0\n", "")),
            ..Fake::default()
        };
        let failed = install(
            &plan(),
            System::Linux,
            Arch::X86_64,
            &mut fake,
            Arc::default(),
        )
        .unwrap_err();
        assert_eq!(view_fault(&failed), InstallFault::LockMismatch);
        let last = fake.notes.last().expect("a note");
        assert!(last.contains("missing: transformers"), "{last}");
    }

    #[test]
    fn the_packages_line_follows_the_plan() {
        let chat = plan();
        assert_eq!(
            view_packages(chat.hash_check(System::Linux, Arch::X86_64)),
            Packages::HashChecked
        );
        assert_eq!(
            view_packages(chat.hash_check(System::Windows, Arch::X86_64)),
            Packages::HashChecked
        );
        assert_eq!(
            view_packages(chat.hash_check(System::Linux, Arch::Aarch64)),
            Packages::PlatformNotLocked
        );
        let training =
            InstallPlan::in_workspace(Path::new("/nowhere/flinttrade"), Profile::Training);
        assert_eq!(
            view_packages(training.hash_check(System::MacOs, Arch::Aarch64)),
            Packages::TrainingNotLocked
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_process_runner_writes_the_lock_before_its_step() {
        let dir =
            std::env::temp_dir().join(format!("flinttrade-studio-lock-{}", std::process::id()));
        let mut exec = ProcessExec::new(dir.join("install.log"));
        let lock_file = dir.join("home").join("flinttrade").join("studio-lock.txt");
        let step = Step {
            purpose: Purpose::HashInstall,
            program: "sh".to_owned(),
            args: vec![
                "-c".to_owned(),
                "cat \"$0\"".to_owned(),
                lock_file.to_string_lossy().into_owned(),
            ],
            env: Vec::new(),
            cwd: dir.clone(),
            expect_stdout: None,
            check_freeze: None,
            write_first: Some(flinttrade_studio::install::StepFile {
                path: lock_file.clone(),
                text: "anyio==4.13.0\n",
            }),
        };
        let out = exec.exec(&step, true).expect("run");
        assert!(out.success);
        assert_eq!(out.stdout, "anyio==4.13.0\n");
        assert_eq!(
            std::fs::read_to_string(&lock_file).expect("lock"),
            "anyio==4.13.0\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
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
            program: "sh".to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            env: vec![("FLINTTRADE_TEST", "x".to_owned())],
            cwd: dir.clone(),
            expect_stdout: expect,
            check_freeze: None,
            write_first: None,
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
