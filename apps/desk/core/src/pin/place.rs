//! Where the workspace is, found the way `flinttrade_core.workspace` and
//! `flinttrade-store`'s `Workspace::resolve` find it, with `--workspace`
//! first.
//!
//! The order: `--workspace <dir>`, then `FLINTTRADE_WORKSPACE_DIR`, then
//! `FLINTTRADE_HOME`, then the platform default (`~/.flinttrade` on Linux,
//! `~/Library/Application Support/flinttrade` on macOS,
//! `%APPDATA%\flinttrade` on Windows). Unlike Python, the desk never creates
//! the directory.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment variables that choose the workspace, in order.
const VARIABLES: [&str; 2] = ["FLINTTRADE_WORKSPACE_DIR", "FLINTTRADE_HOME"];

/// The workspace directory, or `None` when nothing names one and there is
/// no home directory. `explicit` is `--workspace`. The directory may not
/// exist.
#[must_use]
pub fn resolve(explicit: Option<&Path>) -> Option<PathBuf> {
    resolve_with(explicit, |name| std::env::var_os(name))
}

/// [`resolve`], reading variables through `var`.
pub fn resolve_with(
    explicit: Option<&Path>,
    var: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let var = |name: &str| var(name).filter(|value| !value.is_empty());
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let chosen = explicit.map(Path::to_path_buf).or_else(|| {
        VARIABLES
            .iter()
            .find_map(|name| var(name))
            .map(PathBuf::from)
    });
    let path = match chosen {
        Some(path) => expand_user(path, home.as_deref()),
        None => default_home(var("APPDATA"), home.as_deref())?,
    };
    std::path::absolute(&path).ok()
}

/// `~` at the start becomes the home directory, as Python's `expanduser`.
fn expand_user(path: PathBuf, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path,
    }
}

fn default_home(appdata: Option<OsString>, home: Option<&Path>) -> Option<PathBuf> {
    if cfg!(windows) {
        if let Some(appdata) = appdata {
            return Some(PathBuf::from(appdata).join("flinttrade"));
        }
        return Some(home?.join("AppData").join("Roaming").join("flinttrade"));
    }
    if cfg!(target_os = "macos") {
        return Some(
            home?
                .join("Library")
                .join("Application Support")
                .join("flinttrade"),
        );
    }
    Some(home?.join(".flinttrade"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    const HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

    #[test]
    fn the_option_comes_first() {
        let vars = [
            ("FLINTTRADE_WORKSPACE_DIR", "/w"),
            ("FLINTTRADE_HOME", "/h"),
            (HOME, "/home/me"),
        ];
        let got = resolve_with(Some(Path::new("/given")), env(&vars)).expect("path");
        assert!(got.ends_with("given"));
    }

    #[test]
    fn then_the_variables_in_the_backends_order() {
        let both = [
            ("FLINTTRADE_WORKSPACE_DIR", "/w"),
            ("FLINTTRADE_HOME", "/h"),
        ];
        assert!(resolve_with(None, env(&both)).expect("path").ends_with("w"));
        let home_only = [("FLINTTRADE_WORKSPACE_DIR", ""), ("FLINTTRADE_HOME", "/h")];
        assert!(
            resolve_with(None, env(&home_only))
                .expect("path")
                .ends_with("h")
        );
    }

    #[test]
    fn then_the_platform_default() {
        let vars = [(HOME, "/home/me")];
        let got = resolve_with(None, env(&vars)).expect("path");
        if cfg!(target_os = "macos") {
            assert!(got.ends_with("Library/Application Support/flinttrade"));
        } else if !cfg!(windows) {
            assert_eq!(got, PathBuf::from("/home/me/.flinttrade"));
        }
        assert!(resolve_with(None, env(&[])).is_none());
    }

    #[test]
    fn tilde_and_relative_paths() {
        let vars = [(HOME, "/home/me")];
        let got = resolve_with(Some(Path::new("~/ws")), env(&vars)).expect("path");
        assert!(got.ends_with("ws"));
        assert!(got.starts_with("/home/me") || cfg!(windows));
        let got = resolve_with(Some(Path::new("rel/ws")), env(&vars)).expect("path");
        assert!(got.is_absolute());
    }
}
