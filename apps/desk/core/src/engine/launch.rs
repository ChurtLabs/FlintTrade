//! Starting the engine that was installed with the desk.
//!
//! The installers put `flinttrade-host` beside the desk. The desk starts it
//! when it opens, and it ends when the desk does, however the desk ends: it
//! watches its standard input, which this holds open. When another FlintTrade
//! already answers at the address, or holds the workspace, the new one ends
//! by itself and the desk uses the one that runs. A desk built from source
//! has no engine beside it and starts none.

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
    fs::create_dir_all(logs)?;
    let log = logs.join(LOG_FILE);
    if log.exists() {
        fs::rename(&log, logbook::rotated_path(&log))?;
    }
    let out = File::create(&log)?;
    let mut command = Command::new(program);
    command
        .args(["--listen", &address.socket().to_string()])
        .arg("--stop-with-stdin")
        .stdin(Stdio::piped())
        .stderr(out.try_clone()?)
        .stdout(out);
    if let Some(workspace) = workspace {
        command.env("FLINTTRADE_WORKSPACE_DIR", workspace);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW: no console window opens beside the desk.
        command.creation_flags(0x0800_0000);
    }
    command.spawn().map(|child| OwnEngine { _child: child })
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
        fs::remove_dir_all(&dir).expect("clear");
    }
}
