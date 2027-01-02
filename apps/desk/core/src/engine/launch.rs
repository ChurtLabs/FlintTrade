//! Starting the engine that was installed with the desk.
//!
//! The installers put `flinttrade-host` beside the desk. The desk starts it
//! when it opens, and it ends when the desk does, however the desk ends: it
//! watches its standard input, which this holds open. When another FlintTrade
//! already answers at the address, or holds the workspace, the new one ends
//! by itself and the desk uses the one that runs. `cargo xtask run` puts the
//! engine beside a desk built from source; `cargo run` alone starts none.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use super::http::Address;
use crate::logbook;

/// The engine's program, without the system's ending.
const PROGRAM: &str = "flinttrade-host";
/// Its log, beside the desk's.
const LOG_FILE: &str = "engine.log";

/// An engine this desk started. Dropping it stops the engine.
#[derive(Debug)]
pub struct OwnEngine {
    _child: Child,
}

/// The engine installed beside this desk, if there is one.
#[must_use]
pub fn installed() -> Option<PathBuf> {
    beside(&std::env::current_exe().ok()?)
}

fn beside(desk: &Path) -> Option<PathBuf> {
    let program = desk.with_file_name(format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX));
    program.is_file().then_some(program)
}

/// Has `program` put back the backup that waits for this start, and waits until it has. This goes before the desk reads or opens anything
/// of its own: a restore brings back the PIN and the layouts too, and Windows
/// replaces no file that is open.
pub fn finish_restore(program: &Path, workspace: Option<&Path>, logs: &Path) {
    let done = new_log(logs).and_then(|log| {
        command(program, workspace, &log)?
            .arg("--finish-restore")
            .stdin(Stdio::null())
            .status()
    });
    logbook::note(&match done {
        Ok(ended) => format!("engine: looked after the backup that waited ({ended})"),
        Err(e) => format!("engine: cannot put the backup back ({e})"),
    });
}

/// Starts `program` to answer at `address`, on `workspace` when the desk was
/// given one. Its log goes in `logs`, with the last start's kept beside it.
///
/// # Errors
///
/// When the log cannot be made or the program cannot be started.
pub fn start(
    program: &Path,
    address: Address,
    workspace: Option<&Path>,
    logs: &Path,
) -> io::Result<OwnEngine> {
    command(program, workspace, &new_log(logs)?)?
        .args(["--listen", &address.socket().to_string()])
        .arg("--stop-with-stdin")
        .stdin(Stdio::piped())
        .spawn()
        .map(|child| OwnEngine { _child: child })
}

/// The engine's log, empty, with the last one kept beside it.
fn new_log(logs: &Path) -> io::Result<File> {
    fs::create_dir_all(logs)?;
    let log = logs.join(LOG_FILE);
    if log.exists() {
        fs::rename(&log, logbook::rotated_path(&log))?;
    }
    File::create(&log)
}

/// `program` on `workspace`, writing to `log`.
fn command(program: &Path, workspace: Option<&Path>, log: &File) -> io::Result<Command> {
    let mut command = Command::new(program);
    command.stderr(log.try_clone()?).stdout(log.try_clone()?);
    if let Some(workspace) = workspace {
        command.env("FLINTTRADE_WORKSPACE_DIR", workspace);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: no console window opens beside the desk.
        command.creation_flags(0x0800_0000);
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_engine_beside_the_desk_is_started() {
        let dir = std::env::temp_dir().join(format!("desk-launch-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("folder");
        let desk = dir.join("flinttrade-desk");
        assert_eq!(beside(&desk), None);
        let engine = dir.join(format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX));
        fs::write(&engine, "").expect("engine");
        assert_eq!(beside(&desk), Some(engine));
        fs::remove_dir_all(&dir).expect("clear");
    }

    #[cfg(unix)]
    #[test]
    fn it_is_told_where_and_ends_with_the_desk() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("desk-engine-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("folder");
        let program = dir.join(PROGRAM);
        fs::write(
            &program,
            "#!/bin/sh\necho \"$@\" at \"$FLINTTRADE_WORKSPACE_DIR\"\ncat\necho ended\n",
        )
        .expect("script");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("mode");
        let address = Address::parse("http://127.0.0.1:5199").expect("address");
        let log = dir.join(LOG_FILE);
        for _ in 0..2 {
            let mut engine = start(&program, address, Some(Path::new("/w")), &dir).expect("start");
            drop(engine._child.stdin.take());
            assert!(engine._child.wait().expect("ended").success());
            assert_eq!(
                fs::read_to_string(&log).expect("log"),
                "--listen 127.0.0.1:5199 --stop-with-stdin at /w\nended\n"
            );
        }
        assert!(logbook::rotated_path(&log).exists());

        // This one is over when the call returns.
        finish_restore(&program, Some(Path::new("/w")), &dir);
        assert_eq!(
            fs::read_to_string(&log).expect("log"),
            "--finish-restore at /w\nended\n"
        );
        fs::remove_dir_all(&dir).expect("clear");
    }
}
