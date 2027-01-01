//! The Mac's keychain, through `/usr/bin/security`, Apple's own tool for it.
//!
//! macOS lets the program that made an entry read it, and asks the user for
//! their password when another does. FlintTrade's Mac builds have no Apple
//! certificate, so each new version is another program to it, and after an
//! update the broker keys would stay locked. Apple's tool stays the same one.
//! The price is that any program this user runs can read the entry through
//! it, as with Secret Service and Credential Manager.

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use data_encoding::HEXLOWER;

/// The longest line, its end included, that the tool reads whole.
const LONGEST_LINE: usize = 4095;
/// The tool's answer when there is no such entry.
const NOT_FOUND: i32 = 44;

/// Apple's tool.
pub(crate) struct Security {
    tool: PathBuf,
}

impl Default for Security {
    fn default() -> Self {
        // The whole path, so that no other `security` is run.
        Self {
            tool: "/usr/bin/security".into(),
        }
    }
}

impl Security {
    /// The secret of `entry` under `service`; `None` when there is none.
    pub(crate) fn read(&self, service: &str, entry: &str) -> io::Result<Option<String>> {
        let Some(done) = self.about("find-generic-password", service, entry, &["-w"])? else {
            return Ok(None);
        };
        let secret = HEXLOWER
            .decode(done.stdout.trim_ascii())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok());
        secret.map(Some).ok_or(io::ErrorKind::InvalidData.into())
    }

    /// Keeps `secret` as `entry` under `service`, over one that is there.
    pub(crate) fn keep(&self, service: &str, entry: &str, secret: &str) -> io::Result<()> {
        plain(entry)?;
        // In hex nothing needs quotes, and the tool gives it back unchanged.
        let secret = HEXLOWER.encode(secret.as_bytes());
        let line = format!("add-generic-password -U -s '{service}' -a {entry} -w {secret}\n");
        if line.len() > LONGEST_LINE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // On its input, since every program can read a command line.
        let mut tool = Command::new(&self.tool)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let told = tool
            .stdin
            .take()
            .map_or(Err(io::ErrorKind::BrokenPipe.into()), |mut input| {
                input.write_all(line.as_bytes())
            });
        let done = tool.wait()?;
        told?;
        if done.success() {
            Ok(())
        } else {
            Err(refused())
        }
    }

    /// Removes `entry` under `service`, if it is there.
    pub(crate) fn forget(&self, service: &str, entry: &str) -> io::Result<()> {
        self.about("delete-generic-password", service, entry, &[])
            .map(drop)
    }

    /// Runs `command` on `entry`; `None` when there is no such entry.
    fn about(
        &self,
        command: &str,
        service: &str,
        entry: &str,
        more: &[&str],
    ) -> io::Result<Option<Output>> {
        plain(entry)?;
        let done = Command::new(&self.tool)
            .args([command, "-s", service, "-a", entry])
            .args(more)
            .stdin(Stdio::null())
            .output()?;
        match done.status.code() {
            Some(0) => Ok(Some(done)),
            Some(NOT_FOUND) => Ok(None),
            _ => Err(refused()),
        }
    }
}

/// An entry's name is letters and digits, so the tool can't misread it.
fn plain(entry: &str) -> io::Result<()> {
    let plain = !entry.is_empty() && entry.bytes().all(|byte| byte.is_ascii_alphanumeric());
    if plain {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

/// The tool's own words stay here: they could name what it holds.
fn refused() -> io::Error {
    io::Error::other("the system keychain refused")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    const SERVICE: &str = "FlintTrade vault";

    /// A stand-in for Apple's tool: one file an entry, and a list of every
    /// command line it was started with.
    const STAND_IN: &str = r#"#!/bin/sh
service='FlintTrade vault'
here=$(dirname "$0")
echo "$*" >> "$here/lines"
case "$1" in
-i)
    read -r line
    eval "set -- $line"
    [ "$1 $2 $3 $4 $5 $7" = "add-generic-password -U -s $service -a -w" ] || exit 2
    echo "$8" > "$here/entry-$6" ;;
find-generic-password)
    [ "$2 $3 $4 $6" = "-s $service -a -w" ] || exit 2
    [ -e "$here/locked" ] && exit 36
    cat "$here/entry-$5" 2>/dev/null || exit 44 ;;
delete-generic-password)
    [ "$2 $3 $4" = "-s $service -a" ] || exit 2
    rm "$here/entry-$5" 2>/dev/null || exit 44 ;;
*) exit 2 ;;
esac
"#;

    fn stand_in() -> (tempfile::TempDir, Security) {
        let dir = tempfile::tempdir().expect("dir");
        let tool = dir.path().join("security");
        fs::write(&tool, STAND_IN).expect("script");
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).expect("mode");
        // Another test that starts a program just now may hold the script open
        // for writing, and Linux runs no such file.
        while Command::new(&tool)
            .output()
            .is_err_and(|error| error.kind() == io::ErrorKind::ExecutableFileBusy)
        {
            std::thread::yield_now();
        }
        fs::remove_file(dir.path().join("lines")).expect("its first line");
        (dir, Security { tool })
    }

    #[test]
    fn a_password_is_kept_read_and_forgotten() {
        let (_dir, security) = stand_in();
        assert_eq!(security.read(SERVICE, "ab12").expect("read"), None);
        // Quotes, spaces, other scripts and a line's end all come back.
        for secret in ["a stand-in", "it's \"$HOME\" \\ `id`", "கடவு\nச்சொல்"] {
            security.keep(SERVICE, "ab12", secret).expect("kept");
            let back = security.read(SERVICE, "ab12").expect("read");
            assert_eq!(back.as_deref(), Some(secret));
        }
        security.forget(SERVICE, "ab12").expect("forgotten");
        assert_eq!(security.read(SERVICE, "ab12").expect("read"), None);
        security.forget(SERVICE, "ab12").expect("nothing to forget");
    }

    #[test]
    fn the_password_is_never_on_a_command_line() {
        let (dir, security) = stand_in();
        security.keep(SERVICE, "ab12", "sesame").expect("kept");
        let lines = fs::read_to_string(dir.path().join("lines")).expect("lines");
        assert_eq!(lines, "-i\n");
    }

    #[test]
    fn a_locked_keychain_is_an_error_and_not_an_empty_one() {
        let (dir, security) = stand_in();
        security.keep(SERVICE, "ab12", "sesame").expect("kept");
        fs::write(dir.path().join("locked"), "").expect("lock");
        assert!(security.read(SERVICE, "ab12").is_err());
    }

    #[test]
    fn what_the_tool_would_misread_is_refused_before_it_runs() {
        let (dir, security) = stand_in();
        // It splits a longer line, which could hide a failure.
        assert!(security.keep(SERVICE, "ab12", &"x".repeat(2100)).is_err());
        for entry in ["", "a b", "a\nb", "-w", "a'b"] {
            assert!(security.keep(SERVICE, entry, "sesame").is_err(), "{entry}");
            assert!(security.read(SERVICE, entry).is_err(), "{entry}");
            assert!(security.forget(SERVICE, entry).is_err(), "{entry}");
        }
        assert!(!dir.path().join("lines").exists());
    }
}
