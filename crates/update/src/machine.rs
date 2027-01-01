//! The parts of an installation that differ from system to system.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde::{Deserialize, Serialize};

/// How FlintTrade was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Package {
    /// One AppImage file, wherever the user keeps it.
    AppImage,
    /// The Debian package.
    Deb,
    /// The Windows installer, for this user only.
    Windows,
    /// The app from the macOS disk image.
    Mac,
}

/// An installed FlintTrade: how, and the program that opens the desk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// How it was installed.
    pub package: Package,
    /// The desk's program, or the AppImage.
    pub desk: PathBuf,
}

impl Place {
    /// Where the FlintTrade that runs this program is installed. `None` when
    /// it was built from source.
    #[must_use]
    pub fn here() -> Option<Self> {
        let program = std::env::current_exe().ok()?;
        let image = std::env::var_os("APPIMAGE").map(PathBuf::from);
        let mount = std::env::var_os("APPDIR").map(PathBuf::from);
        Self::of(&program, image.as_deref(), mount.as_deref())
    }

    fn of(program: &Path, image: Option<&Path>, mount: Option<&Path>) -> Option<Self> {
        let desk =
            program.with_file_name(format!("flinttrade-desk{}", std::env::consts::EXE_SUFFIX));
        let place = |package, desk| Some(Self { package, desk });
        if cfg!(target_os = "linux") && cfg!(target_arch = "x86_64") {
            // Another program's AppImage may have started this one.
            if let (Some(image), Some(mount)) = (image, mount)
                && program.starts_with(mount)
                && image.is_file()
            {
                return place(Package::AppImage, image.to_path_buf());
            }
            let owned = Path::new("/var/lib/dpkg/info/flinttrade-desk.list").is_file();
            if owned && program.starts_with("/usr/bin") {
                return place(Package::Deb, desk);
            }
        }
        if cfg!(windows) && program.with_file_name("uninstall.exe").is_file() {
            return place(Package::Windows, desk);
        }
        if cfg!(target_os = "macos") && app_of(&desk).is_some() {
            return place(Package::Mac, desk);
        }
        None
    }
}

/// The `.app` folder a macOS program is in.
fn app_of(program: &Path) -> Option<&Path> {
    program
        .ancestors()
        .find(|path| path.extension() == Some(OsStr::new("app")))
}

/// Why an installer did not install.
#[derive(Debug)]
pub struct NotInstalled {
    /// What went wrong.
    pub error: io::Error,
    /// Whether the version that was there may have been changed. When it
    /// was not, it can simply be opened again.
    pub changed: bool,
}

impl NotInstalled {
    /// The version that was there still is, whole.
    #[must_use]
    pub fn unchanged(error: io::Error) -> Self {
        Self {
            error,
            changed: false,
        }
    }

    /// Nobody knows what the installer did before it failed.
    #[must_use]
    pub fn part_way(error: io::Error) -> Self {
        Self {
            error,
            changed: true,
        }
    }
}

/// What the helper does to the computer. A test stands in for it.
pub trait Machine {
    /// Install the file at `installer` over the FlintTrade that is there.
    ///
    /// # Errors
    ///
    /// When the installer cannot be run, or says it failed.
    fn install(&mut self, installer: &Path, sha256: &str) -> Result<(), NotInstalled>;

    /// Open the desk, which starts its engine.
    ///
    /// # Errors
    ///
    /// When the program cannot be started.
    fn open(&mut self) -> io::Result<()>;

    /// Whether the desk that [`Machine::open`] opened has ended.
    fn has_ended(&mut self) -> bool;

    /// End the desk that [`Machine::open`] opened.
    fn close(&mut self);
}

/// The computer FlintTrade runs on.
#[derive(Debug)]
pub struct ThisComputer {
    place: Place,
    workspace: PathBuf,
    desk: Option<Child>,
}

impl ThisComputer {
    /// The FlintTrade at `place`, which uses `workspace`.
    #[must_use]
    pub fn new(place: Place, workspace: &Path) -> Self {
        Self {
            place,
            workspace: workspace.to_path_buf(),
            desk: None,
        }
    }
}

/// Copies the package to a folder only root can write, checks it there, then
/// installs that copy, so nothing can swap it in between.
const INSTALL_DEB: &str = r#"set -eu
umask 022
dir=$(mktemp -d /var/tmp/flinttrade-update.XXXXXX)
trap 'rm -rf "$dir"' EXIT
chmod 755 "$dir"
cp -- "$1" "$dir/flinttrade.deb"
echo "$2  $dir/flinttrade.deb" | sha256sum --check --strict --status
DEBIAN_FRONTEND=noninteractive apt-get install -y --allow-downgrades "$dir/flinttrade.deb"
"#;

impl Machine for ThisComputer {
    fn install(&mut self, installer: &Path, sha256: &str) -> Result<(), NotInstalled> {
        match self.place.package {
            Package::AppImage => {
                replace_file(installer, &self.place.desk).map_err(NotInstalled::unchanged)
            }
            Package::Deb => {
                let mut command = Command::new("/usr/bin/pkexec");
                command
                    .args(["/bin/sh", "-c", INSTALL_DEB, "flinttrade-update"])
                    .arg(installer)
                    .arg(sha256);
                run(&mut command, &PKEXEC_REFUSED)
            }
            // Silent, into the folder of the installation it finds.
            Package::Windows => run(Command::new(installer).arg("/S"), &[]),
            Package::Mac => app_of(&self.place.desk)
                .ok_or_else(|| io::Error::other("FlintTrade is not in an app folder"))
                .and_then(|app| install_app(installer, app))
                .map_err(NotInstalled::unchanged),
        }
    }

    fn open(&mut self) -> io::Result<()> {
        let mut command = Command::new(&self.place.desk);
        command
            .env("FLINTTRADE_WORKSPACE_DIR", &self.workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        own_environment(&mut command);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        self.desk = Some(command.spawn()?);
        Ok(())
    }

    fn has_ended(&mut self) -> bool {
        self.desk
            .as_mut()
            .is_none_or(|desk| !matches!(desk.try_wait(), Ok(None)))
    }

    fn close(&mut self) {
        if let Some(mut desk) = self.desk.take() {
            // An AppImage without FUSE runs the desk as a child of its own.
            #[cfg(unix)]
            if let Some(group) = i32::try_from(desk.id())
                .ok()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = desk.kill();
            let _ = desk.wait();
        }
    }
}

/// Without what an AppImage sets for its own programs, which is about to
/// point at a version that is gone.
fn own_environment(command: &mut Command) {
    for name in ["APPIMAGE", "APPDIR", "ARGV0", "OWD", "LD_LIBRARY_PATH"] {
        command.env_remove(name);
    }
}

/// Starts `command` so that it goes on when FlintTrade closes, with no window.
///
/// # Errors
///
/// When it does not start.
pub fn start_apart(command: &mut Command) -> io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    own_environment(command);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    // CREATE_NO_WINDOW, and a group of its own.
    std::os::windows::process::CommandExt::creation_flags(command, 0x0800_0200);
    command.spawn().map(|_| ())
}

/// How pkexec ends when the user closes its password box, and when it may
/// not ask. The installer has not run then.
const PKEXEC_REFUSED: [i32; 2] = [126, 127];

/// Runs an installer that did nothing when it ends with one of `refused`.
fn run(command: &mut Command, refused: &[i32]) -> Result<(), NotInstalled> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(NotInstalled::unchanged)?;
    if output.status.success() {
        return Ok(());
    }
    if output
        .status
        .code()
        .is_some_and(|code| refused.contains(&code))
    {
        return Err(NotInstalled::unchanged(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the computer's password was not given",
        )));
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let last = said.lines().rev().find(|line| !line.trim().is_empty());
    Err(NotInstalled::part_way(io::Error::other(format!(
        "the installer ended with {}{}",
        output.status,
        last.map(|line| format!(": {}", line.trim()))
            .unwrap_or_default()
    ))))
}

/// Runs one of the system's own tools.
fn tool(command: &mut Command) -> io::Result<()> {
    run(command, &[]).map_err(|failed| failed.error)
}

/// Puts a copy of `new` in place of `old` in one step.
fn replace_file(new: &Path, old: &Path) -> io::Result<()> {
    let mut name = old.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let beside = old.with_file_name(name);
    fs::copy(new, &beside)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&beside, fs::Permissions::from_mode(0o755))?;
    }
    // Windows flushes only a file that was opened for writing.
    fs::OpenOptions::new()
        .append(true)
        .open(&beside)?
        .sync_all()?;
    fs::rename(&beside, old)
}

/// Copies the app out of the disk image and swaps it with `app`.
fn install_app(image: &Path, app: &Path) -> io::Result<()> {
    let name = app.file_name().unwrap_or_default();
    let mount = image.with_extension("mounted");
    fs::create_dir_all(&mount)?;
    tool(
        Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
            .arg(&mount)
            .arg(image),
    )?;
    let fresh = app.with_extension("app-new");
    let old = app.with_extension("app-old");
    let copied = (|| {
        for left in [&fresh, &old] {
            if left.exists() {
                fs::remove_dir_all(left)?;
            }
        }
        tool(
            Command::new("/usr/bin/ditto")
                .arg(mount.join(name))
                .arg(&fresh),
        )
    })();
    let _ = tool(
        Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&mount),
    );
    let _ = fs::remove_dir(&mount);
    copied?;
    fs::rename(app, &old)?;
    if let Err(error) = fs::rename(&fresh, app) {
        fs::rename(&old, app)?;
        return Err(error);
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_build_from_source_is_never_updated() {
        let source = Path::new("/home/a/FlintTrade/target/release/flinttrade-host");
        assert_eq!(Place::of(source, None, None), None);
        // Started from some other program's AppImage.
        let image = std::env::current_exe().expect("a file");
        let mount = Path::new("/tmp/.mount_editor");
        assert_eq!(Place::of(source, Some(&image), Some(mount)), None);
        let inside = mount.join("usr/bin/flinttrade-host");
        let place = Place::of(&inside, Some(&image), Some(mount)).expect("place");
        assert_eq!((place.package, place.desk), (Package::AppImage, image));
    }

    #[cfg(unix)]
    #[test]
    fn only_a_refusal_says_that_nothing_changed() {
        let ends = |code: &str| {
            run(
                Command::new("/bin/sh").args(["-c", &format!("echo no >&2; exit {code}")]),
                &PKEXEC_REFUSED,
            )
        };
        assert!(ends("0").is_ok());
        let refused = ends("126").expect_err("refused");
        assert!(!refused.changed);
        assert!(refused.error.to_string().contains("password"));
        let failed = ends("100").expect_err("failed");
        assert!(failed.changed);
        assert!(failed.error.to_string().ends_with(": no"));
        let missing = run(&mut Command::new("/nowhere/pkexec"), &[]).expect_err("missing");
        assert!(!missing.changed);
    }

    #[test]
    fn an_appimage_is_replaced_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (old, new) = (
            dir.path().join("FlintTrade.AppImage"),
            dir.path().join("download"),
        );
        fs::write(&old, "old").expect("old");
        fs::write(&new, "new").expect("new");
        replace_file(&new, &old).expect("replace");
        assert_eq!(fs::read_to_string(&old).expect("read"), "new");
        assert_eq!(fs::read_dir(dir.path()).expect("list").count(), 2);
    }
}
